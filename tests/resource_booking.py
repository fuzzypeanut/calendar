"""Test PRD 0057 with live Calendar, Authorization and Audit in run-service.sh."""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import sys
from threading import Barrier
from urllib.parse import urlencode
from uuid import uuid4

from service import ACTOR, OTHER, request, write


ADMIN = "admin/resources"
DEVICE = dict(device_protocol="caldav", device_books=["personal"])


def manage(body=None, **options):
    return request(body, path=ADMIN, management=True, **options)


def timestamp(value):
    return value.strftime("%Y-%m-%dT%H:%M:%SZ")


def window(start, end, **params):
    return "?" + urlencode(dict(start=timestamp(start), end=timestamp(end), **params))


def busy(resource, start, end, **options):
    return request(path="resources/availability", query=window(start, end, resourceId=resource), **options)


def proposal(resource, start, minutes=60, count=1, frequency="once", policy=1):
    return dict(operation="create", resourceId=resource, resourceRevision=policy, schedule=dict(
        start=timestamp(start)[:-1], end=timestamp(start + timedelta(minutes=minutes))[:-1],
        timezone="UTC", frequency=frequency, count=count))


def book(body, **options):
    return request(body, path="bookings", **options)


def exercise():
    settings = dict(name="Private room", kind="room", open=True, maxMinutes=90, advanceDays=40, maxOccurrences=4)
    creation = dict(operation="create", resource=settings)
    for route in (ADMIN, "resources", "bookings"):
        request(path=route, actor=None, expected=401)
        request(path=route, device=DEVICE, expected=401)
        request(path=route, org="different-organization", expected=403)
    request(creation, path=ADMIN, expected=403)
    manage(creation, actor=OTHER, expected=403)
    manage(creation, device=DEVICE, expected=401)
    request(path="resources", management=True, expected=403)
    assert manage() == request(path="resources") == []
    manage(dict(operation="create", resource={**settings, "maxMinutes": 0}), expected=400)
    key = str(uuid4())
    room = manage(creation, key=key)
    assert room == manage(creation, key=key)
    manage(creation, expected=409)
    equipment = manage(dict(operation="create", resource={**settings, "kind":"equipment",
                        "name":"Projector", "maxOccurrences":1}))["id"]
    resource = room["id"]
    assert {item["id"] for item in request(path="resources", actor=OTHER)} == {resource, equipment}
    assert {**room, **settings} in manage()
    print("PASS room and equipment discovery, separate manager proof, device denial and organization isolation")

    first = (datetime.now(timezone.utc) + timedelta(days=2)).replace(hour=9, minute=0, second=0, microsecond=0)
    hour = timedelta(hours=1)
    day = timedelta(days=1)
    query = window(first - hour, first + day * 10)
    # Both requests are valid, authorized and distinct. Exactly one can commit.
    start = Barrier(2)
    def compete(actor):
        start.wait(timeout=5)
        return book(proposal(resource, first), actor=actor, expected=(200,409))
    with ThreadPoolExecutor(max_workers=2) as pool:
        outcomes = list(pool.map(compete, (ACTOR, OTHER)))
    assert sum("id" in result for result in outcomes) == 1, outcomes
    winner, loser = (ACTOR, OTHER) if "id" in outcomes[0] else (OTHER, ACTOR)
    won = next(result for result in outcomes if "id" in result)
    assert next(result for result in outcomes if "code" in result)["code"] == "RESOURCE_BUSY"
    assert request(path="bookings", query=query, actor=loser) == []
    assert [row["id"] for row in request(path="bookings", query=query, actor=winner)] == [won["id"]]
    book(dict(operation="cancel", resourceId=resource, **won), actor=loser, revision=1, expected=412)
    book(proposal(resource, first), org="different-organization", expected=403)
    book(proposal(resource, first), device=DEVICE, expected=401)
    book(proposal(resource, first + hour), actor=loser)
    book(proposal(equipment, first), actor=loser)
    assert busy(resource, first + hour/2, first + hour*1.5, actor=winner) == [
        dict(start=timestamp(first + hour/2), end=timestamp(first + hour*1.5))]
    busy(resource, first, first + day*32, expected=400)
    busy(resource, first, first + day, org="different-organization", expected=403)
    busy(resource, first, first + day, device=DEVICE, expected=401)
    busy(str(uuid4()), first, first + day, expected=404)
    print("PASS one winner under simultaneous booking, independent and adjacent slots, clipped merged busy-only disclosure")

    book(proposal(equipment, first + day, count=2, frequency="daily"), expected=422)
    book(proposal(resource, first + day, minutes=91), expected=422)
    book(proposal(resource, first + day*42), expected=422)
    book(proposal(resource, first + day, count=5, frequency="weekly"), expected=422)
    book(proposal(resource, first + day, count=2), expected=400)
    book(proposal(resource, first + day, policy=2), expected=412)
    # A collision on the last date of the proposed series must not consume the first.
    book(proposal(resource, first + day*3), actor=OTHER)
    book(proposal(resource, first + day*2, count=2, frequency="daily"), expected=409)
    assert busy(resource, first + day*2, first + day*3) == []
    series = proposal(resource, first + day*4, count=3, frequency="daily")
    serial = str(uuid4())
    with ThreadPoolExecutor(max_workers=3) as pool:
        repeated = list(pool.map(lambda _: book(series, key=serial), range(3)))
    created = repeated[0]
    assert all(result == created for result in repeated)
    write("booking-id", created["id"])
    book(proposal(resource, first + day*6), key=serial, expected=409)
    def dates():
        return [item["start"] for item in request(path="bookings", query=query) if item["id"] == created["id"]]
    original = [timestamp(first + day*i) for i in (4,5,6)]
    assert dates() == original
    mine = window(first + day*4, first + day*7, startDate=str((first + day*4).date()), endDate=str((first + day*7).date()))
    blocks = [dict(kind="timed", start=timestamp(first + day*i), end=timestamp(first + day*i + hour)) for i in (4,5,6)]
    own = request(path="availability", query=mine)
    other = request(path="availability", query=mine, actor=OTHER)
    assert all(block in own and block not in other for block in blocks)
    assert "Private room" not in str(own)
    print("PASS scheduling assistance sees only the current member's reservation times")
    update = {**series, **created, "operation":"update"}
    book(update, expected=428)
    book(update, revision=2, expected=400)
    book(update, revision=1, actor=OTHER, expected=412)
    book({**update, "schedule":proposal(resource, first + day*2, count=2, frequency="daily")["schedule"]},
         revision=1, expected=409)
    assert dates() == original
    update["schedule"] = proposal(resource, first + day*7, count=2, frequency="daily")["schedule"]
    revised = book(update, revision=1)
    assert revised == dict(id=created["id"], revision=2)
    assert dates() == [timestamp(first + day*i) for i in (7,8)]
    book(update, revision=1, expected=412)
    assert busy(resource, first + day*4, first + day*7) == []
    print("PASS duration, horizon and repeat policy, atomic series conflicts, concurrent replay and revision checks")

    close = dict(operation="update", resource={**settings, "open": False}, **room)
    manage(close, expected=428)
    closed = manage(close, revision=1)
    manage(close, revision=1, expected=412)
    assert [item["id"] for item in request(path="resources")] == [equipment]
    busy(resource, first, first + day, expected=404)
    book(proposal(resource, first + day, policy=2), expected=404)
    assert len(dates()) == 2
    kept = [row for row in request(path="bookings", query=query) if row["id"] == created["id"]]
    assert len(kept) == 2 and all(not row["canReschedule"] and row["canCancel"] for row in kept)
    cancel = dict(operation="cancel", resourceId=resource, **revised)
    key = str(uuid4())
    book(cancel, revision=2, actor=OTHER, expected=412)
    book({**cancel, "resourceId":str(uuid4())}, revision=2, actor=OTHER, expected=412)
    assert book(cancel, revision=2, key=key) == book(cancel, revision=2, key=key) == dict(id=created["id"], revision=3)
    assert dates() == []
    book(cancel, revision=2, expected=412)
    manage(dict(operation="update", resource=settings, **closed), revision=2)
    book(proposal(resource, first + day*7, count=2, frequency="daily", policy=3), actor=OTHER)
    print("PASS closure preserves reservations and owner cancellation releases all future dates once")


def reading():
    now = datetime.now(timezone.utc)
    slots = busy(sys.argv[2], now, now + timedelta(days=20), actor=OTHER)
    assert slots and all(set(slot) == {"start", "end"} for slot in slots), slots
    print("PASS availability sees committed busy times while another transaction holds the resource for closure")


def withdrawn():
    manage(expected=403)
    assert request(path="resources")
    print("PASS revoking the management grant takes effect on the next request without revoking discovery")


if __name__ == "__main__":
    {"exercise":exercise, "reading":reading, "withdrawn":withdrawn}[sys.argv[1]]()
