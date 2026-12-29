"""What one member stores or shares must not cost another member their own view. Run by run-service.sh."""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import json
import sys
from urllib.error import URLError
from uuid import uuid4

from service import ACTOR, DETAILS, ORG, OTHER, RANGE, ROOT, dav, request, vevent, write

NAMED = RANGE + "&omitted=true"


def calendar(name, access=None):
    entry = dict(id=str(uuid4()), name=name, color="#23716c")
    request(entry, path="calendars", key=entry["id"])
    if access:
        request(dict(revision=0, grant=dict(calendarId=entry["id"], granteeId=OTHER, access=access)),
                path="shares", revision=0)
    return entry["id"]


def titles(answer):
    return {row["details"]["title"] for row in answer}


def shares_prepare():
    """ACTOR shares one ordinary and one crowded calendar with OTHER, who has an event of their own."""
    crowded, ordinary = calendar("Crowded", "availability"), calendar("Ordinary", "full")
    request(dict(operation="create", details={**DETAILS, "title": "Ordinary meeting", "calendarId": ordinary}))
    request(dict(operation="create", details={**DETAILS, "title": "My own event"}), actor=OTHER)
    write("shared-calendars", dict(crowded=crowded, ordinary=ordinary))
    assert titles(request(actor=OTHER)) >= {"My own event", "Ordinary meeting"}
    # The SQL that fills the crowded calendar reads this.
    write("crowded-calendar", crowded)


def shares():
    known = json.loads((ROOT / "shared-calendars").read_text())
    crowded, ordinary = known["crowded"], known["ordinary"]
    # A list without names stays a list; the crowded calendar is left out of it alone.
    plain = request(actor=OTHER)
    assert titles(plain) >= {"My own event", "Ordinary meeting"}, titles(plain)
    assert not any(row["details"].get("calendarId") == crowded for row in plain)
    answer = request(actor=OTHER, query=NAMED)
    assert answer["items"] == plain and answer["moreOmitted"] is False
    assert dict(calendarId=crowded, name="Crowded", reason="events") in answer["omitted"], answer["omitted"]
    assert ordinary not in {row["calendarId"] for row in answer["omitted"]}
    free = request(actor=OTHER, path="availability", query=NAMED)
    assert free["items"] and crowded in {row["calendarId"] for row in free["omitted"]}
    # Asked for alone, the calendar answers with the limit.
    fault = request(actor=OTHER, query=RANGE + "&calendarId=" + crowded, expected=422)
    assert fault["code"] == "RANGE_TOO_DENSE"
    # Its owner's own limits are unchanged.
    request(expected=422)

    def hide(calendar_id, hidden, **options):
        return request(dict(calendarId=calendar_id, hidden=hidden), path="shares/hidden", actor=OTHER, **options)

    for _ in range(2):
        assert hide(crowded, True) == dict(calendarId=crowded, hidden=True)
    answer = request(actor=OTHER, query=NAMED)
    assert answer["items"] == plain and crowded not in {row["calendarId"] for row in answer["omitted"]}
    listed = {row["id"]: row for row in request(path="calendars", actor=OTHER)}
    assert listed[crowded]["hidden"] is True and "hidden" not in listed[ordinary]
    hide(ordinary, True)
    assert "Ordinary meeting" not in titles(request(actor=OTHER))
    hide(ordinary, False)
    assert request(actor=OTHER) == plain
    # Only a calendar that the member received can be hidden, and nobody else notices.
    hide(str(uuid4()), True, expected=403)
    request(dict(calendarId=ordinary, hidden=True), path="shares/hidden", expected=400)
    request(dict(calendarId=ordinary, hidden=True), path="shares/hidden", actor=None, expected=401)
    assert "hidden" not in next(row for row in request(path="calendars") if row["id"] == ordinary)
    print("PASS a crowded shared calendar is left out alone and named, and its recipient can hide it")


def many_shares():
    """One member shares 100 calendars with 30 events each, and a second one a single calendar."""
    answer = request(actor=OTHER, query=NAMED)
    assert {"My own event", "Ordinary meeting", "Of another sharer"} <= titles(answer["items"])
    assert len(answer["items"]) <= 2000
    reasons = {row["name"]: row["reason"] for row in answer["omitted"]}
    assert "Ordinary" not in reasons and "Second sharer" not in reasons, reasons
    assert set(reasons.values()) == {"events", "shares"}, reasons
    assert all(name.startswith("Many ") for name in reasons), reasons
    # The page can list, and so hide, those that are not read.
    listed = {row["id"] for row in request(path="calendars", actor=OTHER)}
    assert {row["calendarId"] for row in answer["omitted"]} <= listed
    print("PASS many shared calendars of one member displace neither the recipient's events nor another member's calendar")


def heavy_shares():
    """One member shares eight calendars of about 85 KB and one of 1.6 MB. The calendars of others have 512 KiB in all,
    unless the member's own events need the large answer of 4 MiB."""
    answer = request(actor=OTHER, query=NAMED)
    assert {"My own event", "Ordinary meeting", "Heavy event"} <= titles(answer["items"])
    names = {row["name"] for row in answer["omitted"]}
    assert "Too heavy" in names and 3 <= len(names) <= 6 and all("eavy" in name for name in names), names
    assert len({row["details"].get("calendarId") for row in answer["items"] if row["details"]["title"] == "Heavy event"}
               ) == 9 - len(names)
    print("PASS shared calendars with long texts are left out and named, and the member's own events stay")


def changed_shares():
    """40 shared calendars with 990 changed occurrences each. Three views of their recipient at once, and meanwhile the
    views of a member who receives nothing. request() waits for five seconds at most."""
    when = sys.argv[2]

    def view(_):
        answer = request(actor=OTHER, query=NAMED)
        assert {"My own event", "Ordinary meeting"} <= titles(answer["items"])
        return sum(row["name"].startswith("Changed ") for row in answer["omitted"])

    with ThreadPoolExecutor(3) as pool:
        views = pool.map(view, range(9))
        others = [request(query=NAMED) for _ in range(20)]
        left_out = set(views)
    assert len(others) == 20
    # The texts of the series alone fill the room after a few calendars; with those of the occurrences none fits.
    assert len(left_out) == 1 and (0 < min(left_out) < 40 if when == "past" else left_out == {40}), left_out
    print(f"PASS thousands of changed occurrences of shared calendars ({when}) delay neither their recipient nor another member")


def invitations():
    first = request(path="invitations", actor=OTHER)
    names = [row["title"] for row in first]
    assert len(first) == 100 and not any(name.startswith("Past") for name in names), names
    assert [row["date"] for row in first] == sorted(row["date"] for row in first)
    last = first[-1]
    second = request(path="invitations", actor=OTHER, query=f"?after={last['date']}/{last['eventId']}")
    every = first + second
    assert len(second) < 100 and len({row["eventId"] for row in every}) == len(every)
    names = [row["title"] for row in every]
    assert sum(name.startswith("Ahead") for name in names) == 130
    assert {"Running series", "Moved occurrence", "Leap series"} <= set(names), names
    assert not any(name.startswith("Past") for name in names), names
    for wrong in ("?after=x", "?after=2026-12-08", "?after=2026-12-08/x", f"?after=2026-12-08/{uuid4()}&eventId={uuid4()}"):
        request(path="invitations", actor=OTHER, query=wrong, expected=400)
    print("PASS invitations are read by date in pages of 100, and past ones do not count")


def add(calendar_id=None, title="Counted", expected=200, actor=OTHER, **details):
    return request(dict(operation="create", details={**DETAILS, "title": title, "calendarId": calendar_id, **details}),
                   actor=actor, expected=expected)


def stored_prepare():
    for name in ("full-calendar", "second-calendar"):
        entry = dict(id=str(uuid4()), name=name, color="#23716c")
        request(entry, path="calendars", key=entry["id"], actor=OTHER)
        write(name, entry["id"])
    series = add((ROOT / "second-calendar").read_text(), title="Counted series",
                 repeat=dict(frequency="daily", interval=1, end=dict(kind="count", count=20)))
    write("counted-series", series["id"])


def stored_calendar():
    """The calendar holds 9,995 events. Its limit is 10,000."""
    full = (ROOT / "full-calendar").read_text()
    with ThreadPoolExecutor(8) as pool:
        answers = list(pool.map(lambda _: add(full, expected=(200, 409)), range(8)))
    made = [answer for answer in answers if "id" in answer]
    assert len(made) == 5 and {answer["code"] for answer in answers if "id" not in answer} == {"EVENT_LIMIT"}, answers
    # Other calendars have room, but nothing moves from there into the full one.
    elsewhere = add()
    moved = dict(operation="update", id=elsewhere["id"], revision=1, details={**DETAILS, "calendarId": full})
    assert request(moved, revision=1, actor=OTHER, expected=409)["code"] == "EVENT_LIMIT"
    # An import is refused as a whole, and a device learns that there is no room.
    ics = (vevent("import-1@example.test", "One").removesuffix(b"END:VCALENDAR\r\n")
           + vevent("import-2@example.test", "Two").split(b"VERSION:2.0\r\n")[1]).decode()
    decisions = {f"import-{n}@example.test": dict(action="create") for n in (1, 2)}
    imported = dict(ics=ics, calendarId=full, decisions=decisions)
    request(dict(operation="delete", id=made[0]["id"], revision=1), revision=1, actor=OTHER)
    assert request(imported, path="import", actor=OTHER, expected=409)["code"] == "EVENT_LIMIT"
    path = f"calendars/{full}/"
    device = dict(actor=OTHER, books=(full,), method="PUT", headers={"If-None-Match": "*"})
    dav(path + "first.ics", body=vevent("device-1@example.test", "First"), expected=201, **device)
    dav(path + "second.ics", body=vevent("device-2@example.test", "Second"), expected=507, **device)
    # What is there can be changed and deleted, and then there is room again.
    changed = dict(operation="update", id=made[1]["id"], revision=1, details={**DETAILS, "title": "Changed", "calendarId": full})
    request(changed, revision=1, actor=OTHER)
    for event, revision in ((made[1], 2), (made[2], 1)):
        request(dict(operation="delete", id=event["id"], revision=revision), revision=revision, actor=OTHER)
    assert request(imported, path="import", actor=OTHER) == dict(applied=2)
    add(full, expected=409)
    print("PASS a calendar takes 10,000 events and no more, also from concurrent writers, imports and devices")


def stored_member():
    """Both calendars hold 10,000 events, and the personal calendar holds a few."""
    assert add(expected=409)["code"] == "EVENT_LIMIT"
    # What is above the limit stays readable.
    assert {"Counted", "My own event"} <= titles(request(actor=OTHER))
    print("PASS a member holds 20,000 events in all calendars together, and keeps what is above it")


def stored_exceptions():
    """20,000 occurrences of the second calendar are cancelled."""
    second, series = (ROOT / "second-calendar").read_text(), (ROOT / "counted-series").read_text()
    change = dict(operation="update", id=series, revision=1, scope="occurrence", occurrence="2026-12-10",
                  details={**DETAILS, "title": "Changed", "calendarId": second})
    assert request(change, revision=1, actor=OTHER, expected=409)["code"] == "EXCEPTION_LIMIT"
    request(dict(operation="delete", id=series, revision=1, scope="occurrence", occurrence="2026-12-10"), revision=1, actor=OTHER)
    print("PASS a calendar takes 20,000 changed occurrences, and one can still be cancelled")


def stored_cancelled():
    """40,000 occurrences of the second calendar are cancelled."""
    series = (ROOT / "counted-series").read_text()
    cancel = dict(operation="delete", id=series, revision=2, scope="occurrence", occurrence="2026-12-11")
    assert request(cancel, revision=2, actor=OTHER, expected=409)["code"] == "EXCEPTION_LIMIT"
    request(dict(operation="delete", id=series, revision=2), revision=2, actor=OTHER)
    print("PASS a calendar takes 40,000 cancelled occurrences, and the series can still be deleted")


def stored_bookings():
    """The member has 499 upcoming reservations."""
    start = (datetime.now(timezone.utc) + timedelta(days=60)).replace(minute=0, second=0, microsecond=0)

    def book(hours, expected=200):
        first = start + timedelta(hours=hours)
        schedule = dict(start=first.strftime("%Y-%m-%dT%H:%M:%S"), end=(first + timedelta(hours=1)).strftime("%Y-%m-%dT%H:%M:%S"),
                        timezone="UTC", frequency="once", count=1)
        return request(dict(operation="create", resourceId=room, resourceRevision=1, schedule=schedule),
                       path="bookings", actor=OTHER, expected=expected)

    room = "00000000-0000-4000-8000-00000000dddd"
    last = book(0)
    assert book(1, expected=409)["code"] == "BOOKING_LIMIT"
    request(dict(operation="cancel", resourceId=room, **last), path="bookings", revision=1, actor=OTHER)
    book(1)
    print("PASS a member has at most 500 upcoming reservations")


def many_groups():
    """Shares with 202 groups. One of them may not be asked about, and OTHER is in calendar-team."""
    assert request(actor=OTHER, query=RANGE + "&q=Group-only")
    names = {entry["name"]: entry["access"] for entry in request(path="calendars", actor=OTHER)}
    assert names["Group fixture"] == "limited" and not any(name.startswith("Team ") for name in names), names
    view = request(actor=OTHER, query=RANGE + "&omitted=true")
    assert view["omitted"] == [] and view["moreOmitted"] is False, view
    print("PASS shares with many groups, and one that may not be asked about, hide nothing else")


def give_up():
    """More requests than Calendar has database connections. Each of them ends its connection after 5 seconds."""
    def ask(_):
        try:
            request(path="resources", actor=OTHER, expected=(200, 503))
        except (TimeoutError, URLError):
            pass

    with ThreadPoolExecutor(16) as pool:
        list(pool.map(ask, range(16)))


def audited():
    entry = dict(id=str(uuid4()), name="Audited calendar", color="#23716c")
    request(entry, path="calendars", key=entry["id"])


if __name__ == "__main__":
    {"many-groups": many_groups, "audited": audited, "give-up": give_up, "shares-prepare": shares_prepare, "shares": shares, "many-shares": many_shares, "heavy-shares": heavy_shares, "changed-shares": changed_shares,
     "invitations": invitations, "stored-prepare": stored_prepare, "stored-calendar": stored_calendar,
     "stored-member": stored_member, "stored-exceptions": stored_exceptions, "stored-cancelled": stored_cancelled, "stored-bookings": stored_bookings}[sys.argv[1]]()
