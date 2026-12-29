"""Answers that are too large are given in parts, and nothing is left out silently."""
from concurrent.futures import ThreadPoolExecutor
import re
import ssl
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from xml.etree import ElementTree

from service import ACTOR, ORG, OTHER, PATH, ROOT, dav, proof, request

BOOK = "00000000-0000-4000-8000-00000000cafe"
SERIES = "00000000-0000-4000-8000-00000000caff"  # 60 series, each with 11 long exceptions
EVENTS = 1200
QUERY = '<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:prop><D:getetag/>%s</D:prop></C:calendar-query>'
MULTIGET = '<C:calendar-multiget xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><prop><C:calendar-data/></prop>%s</C:calendar-multiget>'


def days(first, count, suffix=""):
    def date(day):
        return f"2026-12-{day:02}"
    start, end = date(first), date(first + count)
    return (f"?start={start}T00:00:00Z&end={end}T00:00:00Z&startDate={start}&endDate={end}&calendarId={BOOK}" + suffix)


def report(body, book=BOOK):
    """The hrefs with their data, the hrefs without room, and whether the collection says that it is incomplete."""
    content, _ = dav(f"calendars/{book}/", books=(book,), method="REPORT", body=body.encode())
    given, withheld, incomplete = set(), set(), False
    for item in ElementTree.fromstring(content).findall("{DAV:}response"):
        href, status = item.findtext("{DAV:}href"), item.findtext("{DAV:}status")
        if href.endswith("/"):
            assert " 507 " in status and item.find("{DAV:}error/{DAV:}number-of-matches-within-limits") is not None
            incomplete = True
        elif status:
            assert " 507 " in status, status
            withheld.add(href)
        else:
            given.add(href)
    return given, withheld, incomplete


def web():
    assert request(query=days(1, 12), expected=422)["code"] == "ANSWER_TOO_LARGE"
    assert request(path="availability", query=days(1, 12), expected=422)["code"] == "ANSWER_TOO_LARGE"
    seen = [event["id"] for day in range(1, 13) for event in request(query=days(day, 1))]
    assert len(seen) == len(set(seen)) == EVENTS
    print("PASS a range that is too large for one answer says so, and its days are complete")


def devices():
    given, withheld, incomplete = report(QUERY % "")
    assert len(given) == EVENTS and not withheld and not incomplete
    everything = given
    given, withheld, incomplete = report(QUERY % "<C:calendar-data/>")
    assert given and withheld and incomplete and given | withheld == everything and not given & withheld
    more, rounds, _ = multiget(withheld, BOOK)
    assert given | more == everything
    print(f"PASS a CalDAV report names the events that did not fit, and {rounds} more requests read them all")


    everything, _, _ = report(QUERY % "", SERIES)
    assert len(everything) == 60
    given, requests, cut = multiget(everything, SERIES)
    assert given == everything and cut
    print(f"PASS a CalDAV multiget names the events that did not fit, and {requests} requests read them all")


def multiget(wanted, book):
    """Ask for the events by name, at most 100 at a time, until all are read."""
    wanted, given, requests, cut = set(wanted), set(), 0, 0
    while wanted:
        asked = sorted(wanted)[:100]
        more, rest, incomplete = report(MULTIGET % "".join(f"<href>{href}</href>" for href in asked), book)
        assert more and not incomplete and more | rest == set(asked) and not more & rest
        given |= more
        wanted -= more
        requests += 1
        cut += bool(rest)
    return given, requests, cut


def editors():
    """An editor's device writes to a series with 4,000 private occurrences of 8,192 characters, or 32 KiB, each."""
    book = "00000000-0000-4000-8000-00000000cafd"
    path = f"calendars/{book}/{book}.ics"
    device = dict(actor=OTHER, books=(book,))
    _, headers = dav(path, method="GET", expected=200, **device)

    def remove(_):
        return dav(path, method="DELETE", headers={"If-Match": headers["ETag"]}, expected=None, **device)

    with ThreadPoolExecutor(6) as pool:
        answers = list(pool.map(remove, range(6)))
    # 412: the series has occurrences that are private to its owner. 503: no place in time.
    assert 412 in answers and set(answers) <= {412, 503}, answers
    dav(path, method="GET", expected=200, **device)
    print("PASS an editor's device cannot remove a series with thousands of private occurrences, and Calendar keeps working")


def files():
    assert request(path="export", query="?calendarId=" + BOOK, expected=422)["code"] == "EXPORT_TOO_LARGE"
    uids, after, parts = [], "", 0
    while True:
        part = request(path="export", query=f"?calendarId={BOOK}&parts=true" + after)
        assert len(part) < 2 * 1024 * 1024 + 1024 and part.endswith("END:VCALENDAR\r\n")
        uids += re.findall(r"^UID:(\S+)", part, re.M)
        parts += 1
        following = re.search(r"^X-FUZZYPEANUT-NEXT:(\S+)", part, re.M)
        if not following:
            break
        after = "&after=" + following[1]
    assert parts > 1 and len(uids) == len(set(uids)) == EVENTS, (parts, len(uids))
    print(f"PASS an export that is too large for one file arrives complete in {parts} files")


def others():
    """One member asks for as much as possible. Another member's small requests are answered meanwhile."""
    tls = ssl.create_default_context(cafile=ROOT / "ca.crt")
    tls.load_cert_chain(ROOT / "tls.crt", ROOT / "tls.key")
    body = (QUERY % "<C:calendar-data/>").encode()
    url = PATH.rsplit("/", 1)[0] + f"/dav/calendars/{BOOK}/"

    def expensive(_):
        headers = {"Depth": "1", "Authorization": "Bearer " + proof(ORG, ACTOR, device_protocol="caldav", device_books=[BOOK])}
        try:
            response = urlopen(Request(url, data=body, method="REPORT", headers=headers), context=tls, timeout=90)
        except HTTPError as error:
            response = error
        with response:
            response.read()
            return response.status, response.headers.get("Retry-After")

    with ThreadPoolExecutor(60) as pool:
        asked = [pool.submit(expensive, number) for number in range(120)]
        slowest = answered = 0
        while not all(answer.done() for answer in asked):
            started = time.monotonic()
            request(actor=OTHER)
            slowest = max(slowest, time.monotonic() - started)
            answered += 1
        answers = [answer.result() for answer in asked]
    refused = [retry for status, retry in answers if status == 503]
    # A proof that waited for longer than its 5 seconds gives 401.
    assert {status for status, _ in answers} <= {207, 401, 503} and refused and set(refused) == {"5"}, answers
    assert any(status == 207 for status, _ in answers) and answered >= 5, (answered, answers)
    print(f"PASS {answered} small requests of another member are answered (slowest {slowest:.2f} s) during 120 expensive "
          f"ones, of which {len(refused)} are refused with Retry-After")


if __name__ == "__main__":
    web()
    devices()
    editors()
    files()
    others()
