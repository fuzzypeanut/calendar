"""What one member stores or shares must not cost another member their own view. Run by run-service.sh."""
import json
import sys
from uuid import uuid4

from service import ACTOR, DETAILS, ORG, OTHER, RANGE, ROOT, request, write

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
    """One member shares eight calendars of about 830 KB and one of 1.6 MB. An answer holds 4 MiB."""
    answer = request(actor=OTHER, query=NAMED)
    assert {"My own event", "Ordinary meeting", "Heavy event"} <= titles(answer["items"])
    names = {row["name"] for row in answer["omitted"]}
    assert "Too heavy" in names and 4 <= len(names) <= 7 and all("eavy" in name for name in names), names
    assert len({row["details"].get("calendarId") for row in answer["items"] if row["details"]["title"] == "Heavy event"}
               ) == 9 - len(names)
    print("PASS shared calendars with long texts are left out and named, and the member's own events stay")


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


if __name__ == "__main__":
    {"shares-prepare": shares_prepare, "shares": shares, "many-shares": many_shares, "heavy-shares": heavy_shares,
     "invitations": invitations}[sys.argv[1]]()
