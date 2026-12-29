"""Exercise Calendar over mTLS with real Authorization and Audit in a disposable stack."""
import base64
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import ssl
import subprocess
import sys
from tempfile import NamedTemporaryFile
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen
from uuid import uuid4
from xml.etree import ElementTree

ROOT = Path("/fixture")
ORG = "calendar-test"
ACTOR = "bffffa2f-48e8-4113-9d7c-d0c24c34b64e"
OTHER = "46de3c9a-04d8-41ce-a54e-dde67e4dcbac"
PLUGIN = "org.fuzzypeanut.calendar"
ACTION = PLUGIN + ".personal"
ADMIN = PLUGIN + ".administer"
PATH = f"https://client:8080/api/v1/plugins/{PLUGIN}/events"
RANGE = "?start=2026-12-07T00:00:00Z&end=2026-12-14T00:00:00Z&startDate=2026-12-07&endDate=2026-12-14"
DETAILS = dict(title="Private fixture", description="Confidential notes", location="Private location",
               when=dict(kind="allDay", start="2026-12-08", end="2026-12-09"))


def run(*args):
    return subprocess.check_output(["openssl", *args], cwd=ROOT)


def write(name, value):
    (ROOT / name).write_text(value if isinstance(value, str) else json.dumps(value))


def encoded(value):
    return base64.urlsafe_b64encode(value).decode().rstrip("=")


# The application's roles are named as the deployment controller names a plugin's: <database>_m and <database>_r.
def role_name(service, role):
    return {"migration": "m", "runtime": "r"}[role] if service == "calendar" else role


def prepare():
    for service, slot in (("authorization", "first"), ("calendar", "second"), ("audit", "third")):
        for role in ("migration", "runtime"):
            password = (ROOT / f"{slot}-{role}").read_text().strip()
            write(f"{service}-{role}", f"postgresql://fp_{service}_{role_name(service, role)}:{password}@postgres/fp_{service}?sslrootcert=/fixture/ca.crt")
    for signer in ("identity-fixture", "calendar-audit-fixture"):
        run("genpkey", "-algorithm", "ED25519", "-out", signer + ".pem")
        run("pkey", "-in", signer + ".pem", "-pubout", "-out", signer + ".pub")
    run("genpkey", "-algorithm", "ED25519", "-outform", "DER", "-out", "readiness.pk8")
    workload = "fp.workload." + "0" * 64
    run("pkey", "-inform", "DER", "-in", "readiness.pk8", "-pubout", "-out", "readiness.pub")
    run("genpkey", "-algorithm", "ED25519", "-out", "sharing-identity.key")
    (ROOT / "sharing-cursor.key").write_bytes(os.urandom(32))
    write("identity-names.json", {ACTOR: "Calendar owner", OTHER: "Calendar recipient"})
    write("authorization-trust", {"identity-fixture": {
        "public_key_file": "/fixture/identity-fixture.pub", "scopes": ["authorization:check"]},
        workload: {"public_key_file": "/fixture/readiness.pub", "scopes": ["authorization:sharing-directory", "authorization:application-access"]}})
    write("audit-trust", {"calendar-audit-fixture": {
        "public_key_file": "/fixture/calendar-audit-fixture.pub", "scopes": ["audit:write"]}})
    settings_actions = ["platform.settings.server.manage", "platform.settings.organization.manage", "platform.settings.diagnose"]
    write("ceiling", {"allow": [ACTION, ADMIN, *settings_actions]})
    for org in (ORG, "different-organization"):
        resource = dict(organizationId=org, owner=PLUGIN, type="platform.route", id="personal",
                        capabilityVersion="1.0.0")
        # The calendar owner administers both organizations.
        place = dict(organizationId=org, owner="fp.authorization", type="platform.organization", id=org,
                     capabilityVersion="1.0.0")
        write(f"policy-{org}", dict(organization={"allow": [ACTION, *settings_actions]}, groups={},
              members={ACTOR: {"scopes": {"allow": [ACTION, *settings_actions]}}, OTHER: {"scopes": {"allow": [ACTION]}}},
              entitlements=[*(dict(actorId=who, action=ACTION, effect="allow", resource=resource)
                              for who in (ACTOR, OTHER)),
                            *(dict(actorId=ACTOR, action=name, effect="allow", resource=place)
                              for name in settings_actions)]))
    resource = dict(organizationId=ORG, owner=PLUGIN, type="platform.route", id="personal",
                    capabilityVersion="1.0.0")
    write("group-admission.json", [dict(organizationId=ORG, action=ACTION, resource=resource,
                                      groupIds=["calendar-team", *(f"a-team-{n}" for n in range(1, 201))])])
    policy = json.loads((ROOT / f"policy-{ORG}").read_text())
    write("sharing-admission.json", [dict(issuer=workload, route=resource, action=ACTION,
                                          resourceType="calendar", groupIds=["calendar-team"])])
    policy["sharing_directory"] = {"visibleAccounts": [ACTOR, OTHER],
                                    "visibleGroups": {"calendar-team": "Calendar team"}}
    policy["groups"]["calendar-team"] = {}
    policy["members"][OTHER]["groupIds"] = ["calendar-team"]
    policy["organization"]["allow"].append(ADMIN)
    policy["members"][ACTOR]["scopes"]["allow"].append(ADMIN)
    policy["entitlements"].append(dict(actorId=ACTOR, action=ADMIN, effect="allow",
                                       resource={**resource, "id": "administration"}))
    write(f"policy-{ORG}", policy)
    policy["entitlements"].pop()
    policy["members"][OTHER]["groupIds"] = []
    write("policy-withdrawn", policy)
    write("gateway-ca.crt", (ROOT / "ca.crt").read_text())
    write("application.json", dict(databaseUrl=(ROOT / "calendar-runtime").read_text(),
          authorizationOrigin="https://fp-client:8443", workloadIdentity="fp.workload." + "0" * 64,
          organization=ORG, audit=dict(origin="https://fp-client:9443", issuer="calendar-audit-fixture",
              key=encoded(run("pkey", "-in", "calendar-audit-fixture.pem", "-outform", "DER")))))
    write("application-second.json", {**json.loads((ROOT / "application.json").read_text()),
                                      "organization": "different-organization"})


def proof(org, actor, *, management=False, **device_claims):
    now = int(time.time())
    header = encoded(b'{"alg":"EdDSA","typ":"JWT"}')
    payload = encoded(json.dumps(dict(iss="identity-fixture", aud="fp.authorization", sub=actor,
        scope="authorization:check", iat=now, nbf=now, exp=now + 5, jti=str(uuid4()),
        organization_id=org, action=ADMIN if management else ACTION, resource_owner=PLUGIN, resource_type="platform.route",
        resource_id="administration" if management else "personal", capability_version="1.0.0", **device_claims)).encode())
    message = f"{header}.{payload}"
    with NamedTemporaryFile(dir=ROOT) as body:
        body.write(message.encode())
        body.flush()
        signed = run("pkeyutl", "-sign", "-rawin", "-inkey", "identity-fixture.pem", "-in", body.name)
    return message + "." + encoded(signed)


def request(change=None, *, revision=None, key=None, org=ORG, actor=ACTOR, expected=200, path=None, query=None,
            management=False, device=None, method=None, extra_headers=None):
    tls = ssl.create_default_context(cafile=ROOT / "ca.crt")
    tls.load_cert_chain(ROOT / "tls.crt", ROOT / "tls.key")
    headers = {"Content-Type": "application/json", **(extra_headers or {})}
    if actor:
        headers["Authorization"] = "Bearer " + proof(org, actor, management=management, **(device or {}))
    if change:
        headers["Idempotency-Key"] = key or str(uuid4())
    if revision is not None:
        headers["If-Match"] = f'"{revision}"'
    target = PATH if path is None else PATH.rsplit("/", 1)[0] + "/" + path
    target += (RANGE if change is None and path is None else "") if query is None else query
    try:
        response = urlopen(Request(target, method=method, headers=headers, data=json.dumps(change).encode() if change else None),
                           context=tls, timeout=5)
    except HTTPError as error:
        response = error
    with response:
        assert response.status in (expected if isinstance(expected, tuple) else (expected,)), (
            response.status, expected, response.read())
        if response.headers.get_content_type() == "text/calendar":
            return response.read().decode()
        return None if response.status == 204 else json.load(response)


def ready():
    for _ in range(40):
        try:
            return request()
        except URLError:
            time.sleep(.5)
    raise RuntimeError("Calendar did not become ready")


def settings_levels():
    hours, indicator = PLUGIN + ".working-hours", PLUGIN + ".current-time-indicator"
    personal, effective = "settings/personal", "settings/effective"
    server, organization = "settings/server", "settings/organization"
    diagnosis = "settings/diagnosis/" + OTHER
    samples = {"Effective": [], "Diagnosis": [], "Write": [], "Snapshot": []}

    def read(path, change=None, expected=200, actor=ACTOR, headers=None, org=ORG):
        return request(change, method="PUT" if change else "GET", path=path, expected=expected, actor=actor, org=org,
                       extra_headers=headers, device={"delegated_by": "admin-gateway"})

    def layer(text, locked=False):
        return {"value": text, "locked": locked}

    def proposal(revision, value):
        return {"requestId": str(uuid4()), "revision": revision, "values": {hours: value}}

    def check(text, source, locked=False, show=None):
        # Compare the complete projection, including absence of private event and availability data.
        chosen = None if text is None else dict(layer(text, locked), source=source)
        flag = None if show is None else dict(value=show, source="personal")
        result = {"values": {hours: chosen, indicator: flag}}
        samples["Effective"].append(request(path=effective, actor=OTHER))
        samples["Diagnosis"].append(read(diagnosis))
        assert samples["Diagnosis"][-1] == samples["Effective"][-1] == result
        if text:
            def minute(raw):
                h, m = raw.split(":")
                return int(h) * 60 + int(m)
            start, end = map(minute, text.split("-"))
            saved = request(path="preferences", actor=OTHER)
            assert (saved["start"], saved["end"], saved.get("locked", False)) == (start, end, locked)
            assert saved.get("inherited", False) == (source != "personal")
            assert saved.get("source") == (None if source == "personal" else source)

    for path in (server, organization, diagnosis):
        request(path=path, expected=403)
        read(path, actor=OTHER, expected=403)
    read("settings/diagnosis/" + str(uuid4()), expected=403)
    request(path=effective, actor=None, expected=401)
    # The same administrator cannot reach these settings through another organization.
    for path in (server, organization, personal, effective, diagnosis):
        read(path, expected=403, org="different-organization")
    for path in (server, organization, personal):
        read(path, proposal(0, layer("08:00-16:00")), 403, org="different-organization")
    assert read(server) == read(organization) == request(path=personal, actor=OTHER) == {"revision": 0, "values": {}}
    check(None, None)
    # ACTOR already owns a private event. Its title, calendars and availability cannot appear here.
    assert read("settings/diagnosis/" + ACTOR) == {"values": {
        hours: dict(layer("09:00-17:00"), source="personal"),
        indicator: {"value": False, "source": "personal"}}}
    for value in ("09:00-17:00", layer("09:60-11:00"), layer("9:00-10:00"), layer("18:00-09:00"), layer(7)):
        read(server, proposal(0, value), 400)
    read(server, {**proposal(0, None), "values": {indicator: False}}, 400)
    first = proposal(0, layer("08:00-16:00"))
    request(first, path=server, method="PUT", expected=403)
    started = time.monotonic()
    original = read(server, first)
    # PRD 0066 S-10: the member's effective settings, the diagnosis and the scheduling preferences show the change.
    check("08:00-16:00", "server")
    assert time.monotonic() - started <= 5
    print("PASS a server setting applies to new requests within five seconds")
    assert original == {"revision": 1, "values": first["values"]}
    assert read(server, proposal(0, None), 409) == {"code": "STALE_REVISION"}
    assert read(server, {**first, "values": {hours: None}}, 409) == {"code": "REQUEST_ID_REUSED"}
    read(server, first, 403, actor=OTHER)
    check("08:00-16:00", "server")
    assert read(organization, headers={"X-FP-Include-Inherited": "server"})["inherited"] == first["values"]
    read(organization, proposal(0, layer("09:30-17:30", True)))
    check("09:30-17:30", "organization", True)
    # A lock also refuses the import from an older browser, and the refusal leaves no personal row behind.
    request(dict(start=390, end=870, showTime=True, initialize=True), path="preferences", actor=OTHER, expected=403)
    assert request(path="preferences", actor=OTHER)["unsaved"] is True
    read(organization, proposal(1, layer("09:45-17:45")))
    check("09:45-17:45", "organization")
    # The existing member's earlier choice remains independent.
    assert request(path="preferences") == dict(start=540, end=1020, showTime=False)
    request(proposal(0, layer("07:00-15:00", True)), path=personal, method="PUT", actor=OTHER, expected=400)
    # A choice kept by an older browser is still imported once, although managed hours already apply.
    imported = dict(start=390, end=870, showTime=True)
    assert request(path="preferences", actor=OTHER)["unsaved"] is True
    assert request({**imported, "initialize": True}, path="preferences", actor=OTHER) == imported
    assert request({**imported, "start": 400, "initialize": True}, path="preferences", actor=OTHER) == imported
    assert request(path="preferences", actor=OTHER) == imported
    check("06:30-14:30", "personal", show=True)
    choice = proposal(1, layer("07:00-15:00"))
    choice["values"][indicator] = False
    receipt = request(choice, path=personal, method="PUT", actor=OTHER)
    check("07:00-15:00", "personal", show=False)
    read(organization, proposal(2, layer("10:00-18:00", True)))
    check("10:00-18:00", "organization", True, False)
    request(proposal(2, None), path=personal, method="PUT", actor=OTHER, expected=403)
    legacy = dict(start=600, end=1080, showTime=True)
    request(legacy, path="preferences", actor=OTHER, expected=403)
    request(dict(legacy, inherit=True), path="preferences", actor=OTHER, expected=403)
    request(dict(legacy, indicatorOnly=True), path="preferences", actor=OTHER)
    assert request(choice, path=personal, method="PUT", actor=OTHER) == receipt
    assert request(path=personal, actor=OTHER) == {"revision": 3, "values": {hours: choice["values"][hours], indicator: True}}
    read(server, proposal(1, layer("08:15-16:15", True)))
    check("08:15-16:15", "server", True, True)
    read(organization, proposal(3, None), 403)
    assert read(server, first) == original
    read(server, proposal(2, layer("08:15-16:15")))
    check("10:00-18:00", "organization", True, True)
    read(organization, proposal(3, layer("10:00-18:00")))
    check("07:00-15:00", "personal", show=True)
    request(proposal(3, None), path=personal, method="PUT", actor=OTHER)
    check("10:00-18:00", "organization", show=True)
    read(organization, proposal(4, None))
    check("08:15-16:15", "server", show=True)
    read(server, proposal(3, None))
    check(None, None, show=True)
    # One writer wins the same revision. A rejected multi-key update cannot change the indicator.
    bad = proposal(4, layer("24:00-25:00"))
    bad["values"] = {indicator: False, **bad["values"]}
    request(bad, path=personal, method="PUT", actor=OTHER, expected=400)
    assert request(path=personal, actor=OTHER) == {"revision": 4, "values": {indicator: True}}
    def clear(_):
        return request({**proposal(4, None), "values": {indicator: None}}, path=personal,
                       method="PUT", actor=OTHER, expected=(200, 409))
    with ThreadPoolExecutor(max_workers=2) as pool:
        outcomes = list(pool.map(clear, range(2)))
    assert {"code": "STALE_REVISION"} in outcomes and {"revision": 5, "values": {}} in outcomes
    check(None, None)
    samples["Write"].extend([first, choice])
    samples["Snapshot"].extend([original, receipt, read(organization)])
    write("settings-responses.json", samples)
    print("PASS Calendar settings, effective hours, locks, restoration, authorization, replay and minimal diagnosis")


def two_deployments(step):
    """PRD 0066 S-4 and S-11: another organization's deployment on the same database shares only the server's values."""
    hours, indicator = PLUGIN + ".working-hours", PLUGIN + ".current-time-indicator"
    home, foreign = ("different-organization", ORG) if step == "second" else (ORG, "different-organization")
    paths = {level: "settings/" + level for level in ("server", "organization", "personal")}

    def call(path, change=None, expected=200, org=home, headers=None):
        admin = path != paths["personal"] and path != "settings/effective"
        return request(change, method="PUT" if change else "GET", path=path, expected=expected, org=org,
                       actor=ACTOR if admin else OTHER, extra_headers=headers,
                       device={"delegated_by": "admin-gateway"} if admin else None)

    def save(level, values, expected=200):
        revision = 0 if expected == 403 else call(paths[level])["revision"]
        return call(paths[level], {"requestId": str(uuid4()), "revision": revision, "values": values}, expected)

    def layer(text):
        return {"value": text, "locked": False}

    def effective():
        result = call("settings/effective")
        assert call("settings/diagnosis/" + OTHER) == result
        return result["values"]

    for attempt in range(40):
        try:
            call(paths["personal"])
            break
        except URLError:
            if attempt == 39:
                raise
            time.sleep(.5)
    # Both policies grant the administrator these routes, so each refusal is the deployment's own.
    for path in (*paths.values(), "settings/effective", "settings/diagnosis/" + OTHER):
        call(path, expected=403, org=foreign)
    if step == "first":
        save("server", {hours: layer("08:00-16:00")})
        save("organization", {hours: layer("10:00-18:00")})
        save("personal", {hours: layer("07:00-15:00"), indicator: False})
    elif step == "second":
        # The server's value already applies here, although this deployment was started after it was saved.
        assert effective() == {hours: dict(layer("08:00-16:00"), source="server"), indicator: None}
        assert call(paths["organization"], headers={"X-FP-Include-Inherited": "server"}) == {
            "revision": 0, "values": {}, "inherited": {hours: layer("08:00-16:00")}}
        assert call(paths["personal"]) == {"revision": 0, "values": {}}
        # Only the installation's administrative organization manages the server level.
        call(paths["server"], expected=403)
        save("server", {hours: None}, 403)
        save("organization", {hours: layer("11:00-19:00")})
        assert effective()[hours] == dict(layer("11:00-19:00"), source="organization")
        save("personal", {hours: layer("12:00-20:00"), indicator: True})
        assert effective() == {hours: dict(layer("12:00-20:00"), source="personal"),
                               indicator: {"value": True, "source": "personal"}}
    else:
        assert effective() == {hours: dict(layer("07:00-15:00"), source="personal"),
                               indicator: {"value": False, "source": "personal"}}
        save("personal", {hours: None, indicator: None})
        assert effective()[hours] == dict(layer("10:00-18:00"), source="organization")
        save("organization", {hours: None})
        assert effective()[hours] == dict(layer("08:00-16:00"), source="server")
        save("server", {hours: None})
        print("PASS two deployments on one database share the server's working hours and nothing else")


def changes():
    assert ready() == []
    request(actor=None, expected=401)
    request(org="different-organization", expected=403)
    preferences = dict(start=540, end=1020, showTime=False)
    assert request(path="preferences") is None
    request(path="preferences", actor=None, expected=401)
    request(path="preferences", org="different-organization", expected=403)
    request({**preferences, "end": 1440}, path="preferences", expected=400)
    request({**preferences, "start": 1020}, path="preferences", expected=400)
    assert request(preferences, path="preferences") == preferences
    assert request(path="preferences", actor=OTHER) is None
    assert request({**preferences, "start": 600, "initialize": True}, path="preferences") == preferences
    assert request(path="preferences") == preferences
    personal = {**preferences, "start": 600}
    assert request(personal, path="preferences") == personal
    reset = {**personal, "inherit": True}
    request({**reset, "initialize": True}, path="preferences", expected=400)
    inherited = {**preferences, "inherited": True}
    assert request(reset, path="preferences") == inherited
    assert request({**personal, "initialize": True}, path="preferences") == inherited
    assert request(path="preferences") == inherited
    assert request(preferences, path="preferences") == preferences
    key = str(uuid4())
    create = dict(operation="create", details=DETAILS)
    with ThreadPoolExecutor(max_workers=4) as pool:
        results = list(pool.map(lambda _: request(create, key=key), range(4)))
    created = results[0]
    settings_levels()
    assert all(result == created for result in results)
    request(dict(operation="create", details={**DETAILS, "title": "Different intent"}), key=key, expected=409)
    assert request(actor=OTHER) == []
    update = dict(operation="update", id=created["id"], revision=1, details={**DETAILS, "title": "Changed"})
    request(update, expected=428)
    request(update, revision=1, actor=OTHER, expected=412)
    assert request(update, revision=1)["revision"] == 2
    request(update, revision=1, expected=412)
    write("event-id", created["id"])
    print("PASS live mTLS and Authorization, organization and actor isolation, concurrent retries and revision checks")


def after_restart():
    rows = ready()
    assert len(rows) == 1 and rows[0]["id"] == (ROOT / "event-id").read_text()
    assert rows[0]["revision"] == 2 and rows[0]["details"]["title"] == "Changed"
    assert request(path="preferences") == dict(start=540, end=1020, showTime=False)
    print("PASS persisted event, revision and personal scheduling preferences after Calendar restart")



def legacy_event():
    query = "?start=2026-01-01T00:00:00Z&end=2026-01-08T00:00:00Z&startDate=2026-01-01&endDate=2026-01-08"
    row, = request(query=query)
    assert row["id"] == "00000000-0000-0000-0000-000000000001"
    assert row["details"]["title"] == "Increment 1 fixture"
    assert "calendarId" not in row["details"] and row["details"]["availability"] == "busy"
    print("PASS existing Increment 1 data retained with personal calendar and busy defaults")


def increment_two():
    name = "Fixture calendar"
    calendar_id = str(uuid4())
    calendar = dict(id=calendar_id, name=name, color="#23716c")
    request(calendar, path="calendars", key=calendar_id)
    assert request(calendar, path="calendars", key=calendar_id) == calendar
    assert request(path="calendars", actor=OTHER) == []
    details = {**DETAILS, "title": "Lunch with Frank", "calendarId": calendar_id}
    request(dict(operation="create", details=details), actor=OTHER, expected=403)
    event = request(dict(operation="create", details=details))
    scope = "?calendarId=" + calendar_id

    def share(level, expected_revision, *, actor=ACTOR, expected=200, key=None):
        return request(dict(revision=expected_revision, grant=dict(calendarId=calendar_id,
                            granteeId=OTHER, access=level)),
                       path="shares", key=key, revision=expected_revision, actor=actor, expected=expected)

    assert request(path="shares", query=scope)["grants"] == []
    grant_id = str(uuid4())
    share("availability", 0, key=grant_id)
    share("availability", 0, key=grant_id)
    share("limited", 0, expected=412)
    busy = request(actor=OTHER)[0]
    assert busy["details"]["title"] == "Busy" and not busy["editable"]
    assert "Lunch with Frank" not in json.dumps(busy) and details["description"] not in json.dumps(busy)
    assert request(actor=OTHER, query=RANGE + "&q=Frank") == []
    assert request(actor=OTHER, path="availability", query=RANGE) == [
        {"kind": "allDay", "start": "2026-12-08", "end": "2026-12-09"}]
    assert request(path="calendars", actor=OTHER)[0]["access"] == "availability"
    request(path="shares", query=scope, actor=OTHER, expected=403)
    share("limited", 1)
    request(path="export", query="?calendarId=" + calendar_id, actor=OTHER, expected=403)
    limited = request(actor=OTHER, query=RANGE + "&q=Frank")[0]
    assert limited["details"]["title"] == "Lunch with Frank" and limited["details"]["description"] == ""
    share("full", 2)
    assert request(actor=OTHER)[0]["details"]["description"] == details["description"]
    shared_export = request(path="export", query="?calendarId=" + calendar_id, actor=OTHER)
    assert "SUMMARY:Lunch with Frank" in shared_export and "ATTENDEE" not in shared_export
    share("editor", 3)
    editable = request(actor=OTHER)[0]
    assert editable["editable"]
    update = dict(operation="update", id=event["id"], revision=1, details={**details, "status": "tentative"})
    assert request(update, actor=OTHER, revision=1)["revision"] == 2
    private = dict(operation="update", id=event["id"], revision=2, details={
        **details, "availability": "free", "visibility": {"kind": "private"}})
    request(private, revision=2)
    assert request(actor=OTHER) == []
    assert "Lunch with Frank" not in request(path="export", query=scope, actor=OTHER)
    request(dict(operation="delete", id=event["id"], revision=3), actor=OTHER, revision=3, expected=412)
    assert request(actor=OTHER, path="availability", query=RANGE) == []
    custom = dict(operation="update", id=event["id"], revision=3, details={
        **details, "visibility": {"kind": "custom", "actors": [OTHER]}})
    request(custom, revision=3)
    assert request(actor=OTHER)[0]["details"]["title"] == "Lunch with Frank"
    share("manager", 4)
    assert request(path="shares", query=scope, actor=OTHER)["grants"][0]["access"] == "manager"
    share(None, 5)
    assert request(actor=OTHER) == []
    request(path="export", query=scope, actor=OTHER, expected=403)
    request(path="shares", query=scope, actor=OTHER, expected=403)
    request(dict(operation="delete", id=event["id"], revision=4), revision=4)
    print("PASS individual availability, limited, full, editor and manager grants, private/custom visibility, search redaction, free/busy and immediate withdrawal")

    recurrence = {**DETAILS, "calendarId": calendar_id, "title": "Every other day fixture",
                  "repeat": {"frequency": "daily", "interval": 2, "end": {"kind": "count", "count": 3}}}
    series = request(dict(operation="create", details=recurrence))
    ics = request(path="export", query="?calendarId=" + calendar_id)
    assert "BEGIN:VCALENDAR\r\n" in ics and "END:VCALENDAR\r\n" in ics
    assert "UID:" + series["id"] + "@calendar.fuzzypeanut" in ics
    assert "RRULE:FREQ=DAILY;INTERVAL=2" in ics
    assert "DTSTART;VALUE=DATE:20261208" in ics
    assert series["id"] not in request(path="export", actor=OTHER)
    request(path="export", actor=None, expected=401)
    request(path="export", org="different-organization", expected=403)
    assert [row["occurrence"] for row in request(query=RANGE + "&q=Every+other")] == [
        "2026-12-08", "2026-12-10", "2026-12-12"]
    request(dict(operation="update", id=series["id"], revision=1, scope="occurrence", occurrence="2026-12-10",
                 details={**details, "title": "Moved occurrence", "when": {
                     "kind": "allDay", "start": "2026-12-11", "end": "2026-12-12"}}), revision=1)
    moved = request(query=RANGE + "&q=Moved+occurrence")[0]
    assert moved["occurrence"] == "2026-12-10" and moved["details"]["when"]["start"] == "2026-12-11"
    request(dict(operation="update", id=series["id"], revision=2, scope="following", occurrence="2026-12-12",
                 details={**recurrence, "title": "Following fixture", "when": {
                     "kind": "allDay", "start": "2026-12-12", "end": "2026-12-13"}}), revision=2)
    following = request(query=RANGE + "&q=Following+fixture")[0]
    assert following["id"] != series["id"] and following["details"]["repeat"]["end"]["count"] == 1
    assert request(query=RANGE + "&q=Moved+occurrence")[0]["occurrence"] == "2026-12-10"
    request(dict(operation="delete", id=series["id"], revision=3, scope="occurrence", occurrence="2026-12-08"),
            revision=3)
    assert not request(query=RANGE + "&q=Every+other")
    assert request(query=RANGE + "&q=Moved+occurrence")
    changed_ics = request(path="export", query="?calendarId=" + calendar_id)
    assert "EXDATE;VALUE=DATE:20261208" in changed_ics
    assert "RECURRENCE-ID;VALUE=DATE:20261210" in changed_ics
    assert "SUMMARY:Moved occurrence" in changed_ics
    request(dict(operation="delete", id=following["id"], revision=1, scope="following", occurrence="2026-12-12"),
            revision=1)
    assert not request(query=RANGE + "&q=Following+fixture")
    request(dict(operation="delete", id=series["id"], revision=4), revision=4)
    request(dict(operation="delete", id=following["id"], revision=2), revision=2)
    assert not request(query=RANGE + "&q=Moved+occurrence")
    print("PASS recurrence expansion, stable exception identity, following split and all three deletion scopes")


    for zone, first, last, valid_dates in [
        ("America/New_York", "2026-03-07", "2026-03-11", ["2026-03-07", "2026-03-09"]),
        ("Europe/Berlin", "2026-03-28", "2026-04-01", ["2026-03-28", "2026-03-30"]),
    ]:
        timed = {**DETAILS, "title": "DST repeat fixture", "when": {"kind": "timed",
            "start": first + "T02:30:00", "end": first + "T03:30:00", "timezone": zone},
            "repeat": {"frequency": "daily", "interval": 1, "end": {"kind": "count", "count": 2}}}
        event = request(dict(operation="create", details=timed))
        query = f"?start={first}T00:00:00Z&end={last}T23:00:00Z&startDate={first}&endDate={last}&q=DST+repeat"
        occurrences = request(query=query)
        assert [row["occurrence"] for row in occurrences] == valid_dates
        assert all(row["details"]["when"]["start"][11:] == "02:30:00" for row in occurrences)
        assert occurrences[0]["start"][11:16] != occurrences[1]["start"][11:16]
        request(dict(operation="delete", id=event["id"], revision=1), revision=1)
    print("PASS recurrence preserves local time and skips spring gaps without consuming count in New York and Berlin")


def provider_exports():
    # Synthetic single-calendar exports. Keep UIDs distinct to exercise the duplicate path per provider.
    receipts = []
    for provider, fields, assertions in [
        ("-//Google Inc//Google Calendar 70.9054//EN", [
            "X-WR-CALNAME:School", "BEGIN:VEVENT", "UID:school@example.test", "DTSTAMP:20260201T120000Z",
            "SUMMARY:School", "DTSTART;VALUE=DATE:20260302", "DTEND;VALUE=DATE:20260304",
            "RRULE:FREQ=WEEKLY;WKST=SU;BYDAY=MO;COUNT=3", "EXDATE;VALUE=DATE:20260309", "END:VEVENT",
        ], ["DTSTART;VALUE=DATE:20260302", "DTEND;VALUE=DATE:20260304", "EXDATE;VALUE=DATE:20260309"]),
        ("-//Microsoft Corporation//Outlook 16.0 MIMEDIR//EN", [
            "BEGIN:VEVENT", "UID:meeting@example.test", "DTSTAMP:20260201T120000Z", "SUMMARY:Meeting",
            "DTSTART;TZID=America/New_York:20260302T090000", "DTEND;TZID=America/New_York:20260302T100000",
            "RRULE:FREQ=WEEKLY;WKST=MO;INTERVAL=2;BYDAY=MO;COUNT=3", "X-MICROSOFT-CDO-BUSYSTATUS:BUSY",
            "END:VEVENT", "BEGIN:VEVENT", "UID:meeting@example.test", "DTSTAMP:20260201T120000Z",
            "RECURRENCE-ID;TZID=America/New_York:20260316T090000", "SUMMARY:Moved meeting",
            "DTSTART;TZID=America/New_York:20260316T110000", "DTEND;TZID=America/New_York:20260316T120000",
            "END:VEVENT",
        ], ["DTSTART;TZID=America/New_York:20260302T090000", "RECURRENCE-ID;TZID=America/New_York:20260316T090000",
            "DTSTART:20260316T150000Z", "SUMMARY:Moved meeting"]),
        ("-//Microsoft Corporation//Outlook 16.0 MIMEDIR//EN", [
            "BEGIN:VTIMEZONE", "TZID:Eastern Standard Time",
            "BEGIN:STANDARD", "DTSTART:16011104T020000", "RRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11",
            "TZOFFSETFROM:-0400", "TZOFFSETTO:-0500", "END:STANDARD",
            "BEGIN:DAYLIGHT", "DTSTART:16010311T020000", "RRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3",
            "TZOFFSETFROM:-0500", "TZOFFSETTO:-0400", "END:DAYLIGHT", "END:VTIMEZONE",
            "BEGIN:VEVENT", "UID:outlook-zone@example.test", "DTSTAMP:20260201T120000Z",
            "SUMMARY:Outlook zone", 'DTSTART;TZID="Eastern Standard Time":20260302T090000',
            "DTEND;TZID=Eastern Standard Time:20260302T100000",
            "RRULE:FREQ=WEEKLY;WKST=MO;INTERVAL=2;BYDAY=MO;COUNT=4",
            "EXDATE;TZID=Eastern Standard Time:20260330T090000", "END:VEVENT",
            "BEGIN:VEVENT", "UID:outlook-zone@example.test", "DTSTAMP:20260201T120000Z",
            "RECURRENCE-ID;TZID=Eastern Standard Time:20260316T090000", "SUMMARY:Outlook zone moved",
            "DTSTART;TZID=Eastern Standard Time:20260316T110000", "DTEND;TZID=Eastern Standard Time:20260316T120000",
            "END:VEVENT",
        ], ["EXDATE;TZID=America/New_York:20260330T090000", "SUMMARY:Outlook zone moved"]),
        ("-//Microsoft Corporation//Outlook 16.0 MIMEDIR//EN", [
            "BEGIN:VTIMEZONE", "TZID:Pacific Standard Time",
            "BEGIN:STANDARD", "DTSTART:16011104T020000", "RRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11",
            "TZOFFSETFROM:-0700", "TZOFFSETTO:-0800", "END:STANDARD",
            "BEGIN:DAYLIGHT", "DTSTART:16010311T020000", "RRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3",
            "TZOFFSETFROM:-0800", "TZOFFSETTO:-0700", "END:DAYLIGHT", "END:VTIMEZONE",
            "BEGIN:VEVENT", "UID:outlook-monthly@example.test", "DTSTAMP:20241201T120000Z",
            "SUMMARY:Outlook monthly", 'DTSTART;TZID="Pacific Standard Time":20250115T080000',
            'DTEND;TZID="Pacific Standard Time":20250115T090000',
            "RRULE:FREQ=MONTHLY;COUNT=12;BYDAY=WE;BYSETPOS=3", "END:VEVENT",
        ], ["DTSTART;TZID=America/Los_Angeles:20250115T080000", "BYDAY=3WE"]),
    ]:
        ics = "\r\n".join(["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:" + provider, *fields, "END:VCALENDAR", ""])
        uid = next(line[4:] for line in fields if line.startswith("UID:"))
        preview = dict(ics=ics)
        request(preview, path="import/preview", org="different-organization", expected=403)
        monthly = "BYSETPOS=" in ics
        eastern = "Eastern Standard Time" in ics
        if monthly:
            for invalid in ("BYDAY=WE;BYSETPOS=2", "BYDAY=MO,WE;BYSETPOS=3"):
                unsupported = ics.replace("BYDAY=WE;BYSETPOS=3", invalid)
                request(dict(ics=unsupported), path="import/preview", expected=422)
                request(dict(ics=unsupported, decisions={uid: {"action": "create"}}), path="import", expected=422)
                assert uid not in request(path="export")
        else:
            for invalid in ("XX", "SU;INTERVAL=2") if "WKST=SU" in ics else ("SU",):
                unsupported = ics.replace("WKST=SU" if "WKST=SU" in ics else "WKST=MO", "WKST=" + invalid)
                request(dict(ics=unsupported), path="import/preview", expected=422)
        if eastern:
            # A fixed March 8 agrees with New York in 2026 but shifts the spring transition in 2027.
            later_conflict = ics.replace("BYDAY=2SU", "BYMONTHDAY=8").replace("16010311", "16010308")
            for invalid in [
                ics.replace("Eastern Standard Time", "Unrecognized Standard Time"),
                ics.replace("TZOFFSETTO:-0400", "TZOFFSETTO:-0300"),
                later_conflict.replace("COUNT=4", "COUNT=32"),
            ]:
                request(dict(ics=invalid), path="import/preview", expected=422)
                request(dict(ics=invalid, decisions={uid: {"action": "create"}}), path="import", expected=422)
                assert uid not in request(path="export")
        item, = request(preview, path="import/preview")["items"]
        expected_exceptions = 0 if monthly else 2 if eastern else 1
        assert item["uid"] == uid and item["exceptions"] == expected_exceptions and item["existing"] is None
        assert uid not in request(path="export")
        payload = dict(ics=ics, decisions={uid: {"action": "create"}})
        key = str(uuid4())
        assert request(payload, path="import", key=key) == {"applied": 1}
        assert request(payload, path="import", key=key) == {"applied": 1}
        request(payload, path="import", expected=412)
        item, = request(preview, path="import/preview")["items"]
        assert item["existing"]["revision"] == 1
        request(preview, path="import/preview", org="different-organization", expected=403)
        exported = request(path="export")
        assert all(fragment in exported for fragment in assertions), exported
        if monthly:
            starts = []
            for start, end in [("2025-01-01", "2025-04-01"), ("2025-04-01", "2025-07-01"),
                               ("2025-07-01", "2025-10-01"), ("2025-10-01", "2026-01-01"),
                               ("2026-01-01", "2026-02-01")]:
                rows = request(query=f"?start={start}T00:00:00Z&end={end}T00:00:00Z"
                                     f"&startDate={start}&endDate={end}&q=Outlook+monthly")
                assert all(row["details"]["when"]["timezone"] == "America/Los_Angeles" for row in rows)
                starts.extend(row["start"][:16] for row in rows)
            assert starts == [
                "2025-01-15T16:00", "2025-02-19T16:00", "2025-03-19T15:00", "2025-04-16T15:00",
                "2025-05-21T15:00", "2025-06-18T15:00", "2025-07-16T15:00", "2025-08-20T15:00",
                "2025-09-17T15:00", "2025-10-15T15:00", "2025-11-19T16:00", "2025-12-17T16:00",
            ]
        if eastern:
            assert "Eastern Standard Time" not in exported
            occurrences = request(query="?start=2026-03-01T00:00:00Z&end=2026-04-15T00:00:00Z"
                                  "&startDate=2026-03-01&endDate=2026-04-15&q=Outlook+zone")
            assert [row["start"][:16] for row in occurrences] == [
                "2026-03-02T14:00", "2026-03-16T15:00", "2026-04-13T13:00"]
            assert all(row["details"]["when"]["timezone"] == "America/New_York" for row in occurrences)
        receipts.append(dict(payload=payload, key=key, uid=uid))
    write("provider-receipts.json", receipts)
    print("PASS Google and Outlook offline previews, recurrence boundaries, duplicate handling and isolation")


def provider_replay():
    ready()
    receipts = json.loads((ROOT / "provider-receipts.json").read_text())
    assert len(receipts) == 4
    for receipt in receipts:
        payload, key = receipt["payload"], receipt["key"]
        assert request(payload, path="import", key=key) == {"applied": 1}
        request(payload, path="import", key=key, org="different-organization", expected=403)
        item, = request(dict(ics=payload["ics"]), path="import/preview")["items"]
        assert item["uid"] == receipt["uid"] and item["existing"]["revision"] == 1
    print("PASS provider imports replay after restart without creating or revising events")


def gap_cutoff():
    # On the final Sunday 02:30 never happens in New York. A date cutoff
    # must not prevent exporting the entire calendar or add another Sunday.
    uid = "spring-gap@example.test"
    source = "\r\n".join([
        "BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Google Inc//Google Calendar 70.9054//EN",
        "BEGIN:VEVENT", "UID:" + uid, "DTSTAMP:20250101T000000Z", "SUMMARY:Spring gap cutoff",
        "DTSTART;TZID=America/New_York:20250302T023000", "DTEND;TZID=America/New_York:20250302T033000",
        "RRULE:FREQ=WEEKLY;UNTIL=20250309T063000Z;BYDAY=SU", "END:VEVENT", "END:VCALENDAR", "",
    ])
    item, = request(dict(ics=source), path="import/preview")["items"]
    assert item["uid"] == uid and item["existing"] is None
    assert request(dict(ics=source, decisions={uid: {"action": "create"}}), path="import") == {"applied": 1}
    exported = request(path="export")
    event, = [block.split("END:VEVENT", 1)[0] for block in exported.split("BEGIN:VEVENT") if "UID:" + uid in block]
    assert "UNTIL=20250308T073000Z" in event and "BYDAY=SU" in event
    copy = "spring-copy@example.test"
    packet = source.split("BEGIN:VEVENT")[0] + "BEGIN:VEVENT" + event.replace(uid, copy) + "END:VEVENT\r\nEND:VCALENDAR\r\n"
    assert request(dict(ics=packet, decisions={copy: {"action": "create"}}), path="import") == {"applied": 1}
    rows = request(query="?start=2025-03-01T00:00:00Z&end=2025-03-24T00:00:00Z"
                         "&startDate=2025-03-01&endDate=2025-03-24&q=Spring+gap+cutoff")
    assert [row["start"][:16] for row in rows] == ["2025-03-02T07:30"] * 2
    print("PASS export and reimport skip a nonexistent time on the inclusive cutoff date")


def interchange():
    provider_exports()
    gap_cutoff()
    uid = "import-round-trip@example.test"
    packet = "\r\n".join([
        "BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Calendar fixture//EN",
        "BEGIN:VEVENT", "UID:" + uid, "DTSTAMP:20261207T120000Z",
        "SUMMARY:Weekend plans", "DTSTART;VALUE=DATE:20261208", "DTEND;VALUE=DATE:20261209",
        "RRULE:FREQ=DAILY;INTERVAL=2;COUNT=3", "EXDATE;VALUE=DATE:20261208",
        "ATTENDEE;ROLE=OPT-PARTICIPANT:mailto:friend@example.test", "END:VEVENT",
        "BEGIN:VEVENT", "UID:" + uid, "DTSTAMP:20261207T120000Z", "SUMMARY:Moved plans",
        "RECURRENCE-ID;VALUE=DATE:20261210", "DTSTART;VALUE=DATE:20261211", "DTEND;VALUE=DATE:20261212",
        "END:VEVENT", "END:VCALENDAR", ""
    ])
    preview = dict(ics=packet)
    assert uid not in request(path="export")
    item, = request(preview,path="import/preview")["items"]
    assert item["uid"] == uid and item["exceptions"] == 2 and item["existing"] is None
    assert uid not in request(path="export")
    request(dict(ics="Not a calendar"),path="import/preview",expected=400)
    request(dict(ics="x"*(241*1024)),path="import/preview",expected=400)
    request(preview,path="import/preview",org="different-organization",expected=403)
    payload = dict(ics=packet,decisions={uid:{"action":"create"}})
    key = str(uuid4())
    assert request(payload,path="import",key=key)=={"applied":1}
    assert request(payload,path="import",key=key)=={"applied":1}
    request(payload,path="import",expected=412)
    item, = request(preview,path="import/preview")["items"]
    assert item["existing"] == {"revision":1,"title":"Weekend plans"}
    ics = request(path="export")
    assert "UID:" + uid in ics
    assert "EXDATE;VALUE=DATE:20261208" in ics and "RECURRENCE-ID;VALUE=DATE:20261210" in ics
    assert "ATTENDEE;ROLE=OPT-PARTICIPANT:mailto:friend@example.test" in ics
    assert "SUMMARY:Moved plans" in ics and uid not in request(path="export",actor=OTHER)
    assert request({**payload,"decisions":{uid:{"action":"skip"}}},path="import")=={"applied":0}
    updated = {**payload,"ics":packet.replace("Weekend plans","Updated plans"),
               "decisions":{uid:{"action":"replace","revision":1}}}
    assert request(updated,path="import")=={"applied":1}
    request(updated,path="import",expected=412)
    assert "SUMMARY:Updated plans" in request(path="export")
    tz_uid = "with-timezone@example.test"
    zoned = "\r\n".join([
        "BEGIN:VCALENDAR","VERSION:2.0","PRODID:-//Calendar fixture//EN","BEGIN:VTIMEZONE",
        "TZID:America/New_York","BEGIN:STANDARD","DTSTART:20261101T020000","TZOFFSETFROM:-0400",
        "TZOFFSETTO:-0500","RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU","END:STANDARD",
        "BEGIN:DAYLIGHT","DTSTART:20260308T020000","TZOFFSETFROM:-0500","TZOFFSETTO:-0400",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU","END:DAYLIGHT","END:VTIMEZONE",
        "BEGIN:VEVENT","UID:"+tz_uid,"DTSTAMP:20261207T120000Z","SUMMARY:Zoned fixture",
        "DTSTART;TZID=America/New_York:20261208T090000","DTEND;TZID=America/New_York:20261208T100000",
        "RRULE:FREQ=WEEKLY;COUNT=2","END:VEVENT","END:VCALENDAR",""
    ])
    assert request(dict(ics=zoned,decisions={tz_uid:{"action":"create"}}),path="import")=={"applied":1}
    downloaded = request(path="export")
    assert "BEGIN:VTIMEZONE\r\nTZID:America/New_York" in downloaded
    assert "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU" in downloaded
    assert "DTSTART;TZID=America/New_York:20261208T090000" in downloaded
    print("PASS ICS preview has no writes, stable UID and recurrence exception round trip, scoped privacy, conflicts and idempotency")


def subscription_setup(address):
    # DNS gives "client" the private address of Calendar itself, where no feed listens.
    write("subscription-policy.json", {"destinations":[dict(origin=f"https://{name}:10443", address=address,
        ca=(ROOT / "ca.crt").read_text()) for name in ("fp-client", "client")]})
    write("subscription.ics", "\r\n".join([
        "BEGIN:VCALENDAR","VERSION:2.0","PRODID:-//Subscription test//EN","BEGIN:VEVENT",
        "UID:test-subscription@example.test","DTSTAMP:20261208T120000Z","SUMMARY:Read-only subscription fixture",
        "DTSTART;VALUE=DATE:20261208","DTEND;VALUE=DATE:20261209","END:VEVENT","END:VCALENDAR",""
    ]))


def subscriptions():
    assert request(path="subscriptions")["enabled"]
    sub = dict(operation="add",id=str(uuid4()),name="Private feed fixture",url="https://fp-client:10443/calendar.ics",minutes=15)
    request({**sub,"url":"https://unapproved.test/calendar.ics"},path="subscriptions",expected=403)
    request({**sub,"url":"https://user@fp-client:10443/calendar.ics"},path="subscriptions",expected=403)
    request(sub,path="subscriptions")
    query = RANGE + "&calendarId=" + sub["id"]
    for _ in range(20):
        events = request(query=query)
        if events:
            break
        time.sleep(1)
    event, = events
    assert event["details"]["title"]=="Read-only subscription fixture" and not event["editable"]
    assert "<write/>" not in privileges(dav(f"calendars/{sub['id']}/",books=(sub["id"],))[0])
    assert request(path="subscriptions",actor=OTHER)["items"]==[]
    request(query=query,actor=OTHER,expected=403)
    request(dict(operation="delete",id=event["id"],revision=event["revision"]),revision=event["revision"],expected=403)
    request(dict(operation="create",details={**DETAILS,"calendarId":sub["id"]}),expected=403)
    request(dict(operation="interval",id=sub["id"],minutes=30),path="subscriptions")
    assert request(path="subscriptions")["items"][0]["minutes"]==30
    redirect = dict(sub,id=str(uuid4()),name="Redirect fixture",url="https://fp-client:10443/redirect")
    request(redirect,path="subscriptions")
    for _ in range(20):
        failures=[item["lastError"] for item in request(path="subscriptions")["items"] if item["id"]==redirect["id"]]
        if failures==["downloadFailed"]:
            break
        time.sleep(1)
    assert failures==["downloadFailed"]
    # The name of an approved destination is never looked up: the download goes to the address that the operator approved.
    pinned = dict(sub,id=str(uuid4()),name="Pinned fixture",url="https://client:10443/calendar.ics")
    request(pinned,path="subscriptions")
    for _ in range(30):
        found, = [item for item in request(path="subscriptions")["items"] if item["id"]==pinned["id"]]
        if found["refreshedAt"] or found["lastError"]:
            break
        time.sleep(1)
    assert found["refreshedAt"] and not found["lastError"],found
    assert len(request(query=RANGE + "&calendarId=" + pinned["id"]))==1
    for id in (sub["id"],redirect["id"],pinned["id"]):
        request(dict(operation="remove",id=id),path="subscriptions")
    assert request(path="subscriptions")["items"]==[]
    print("PASS projected HTTPS subscriptions, destination denial, no external redirect, the approved address whatever DNS says, read-only events and refresh interval")


def subscription_access(step):
    """Driven by subscription-access.sh."""
    if step == "policies":
        current = json.loads((ROOT / "policy-withdrawn").read_text())
        write("policy-access-current", current)
        mine = lambda rule: rule.get("actorId") == ACTOR and rule["action"] == ACTION
        rule = next(filter(mine, current["entitlements"]))
        write("policy-access-grant", {**current, "entitlements": [r for r in current["entitlements"] if not mine(r)]})
        write("policy-access-denied", {**current, "entitlements": [*current["entitlements"], {**rule, "effect": "deny"}]})
        removed = {**current, "members": {k: v for k, v in current["members"].items() if k != ACTOR},
                   "entitlements": [r for r in current["entitlements"] if r.get("actorId") != ACTOR]}
        if directory := current.get("sharing_directory"):
            removed["sharing_directory"] = {**directory, "visibleAccounts": [a for a in directory["visibleAccounts"] if a != ACTOR]}
        write("policy-access-member", removed)
        os.mkfifo(ROOT / "policy-access-gate")
        write("policy-access-organization", {**current, "organization": {"allow": [a for a in current["organization"]["allow"] if a != ACTION]}})
    elif step == "add":
        request(dict(operation="add", id=str(uuid4()), name="Access fixture", url="https://fp-client:10443/calendar.ics", minutes=15), path="subscriptions")
    elif step in ("disable", "enable"):
        # The projection returns enabled accounts only. Written in place: the stub has this file mounted.
        names = {ACTOR: "Calendar owner", OTHER: "Calendar recipient"}
        if step == "disable":
            del names[ACTOR]
        (ROOT / "identity-names.json").write_text(json.dumps(names))
    else:
        item, = request(path="subscriptions")["items"]
        assert item["paused"] is False
        request(dict(operation="remove", id=item["id"]), path="subscriptions")


def caldav():
    device = dict(device_protocol="caldav",device_books=["personal"])
    event = request(dict(operation="create",details=DETAILS))
    path = "calendars/personal/" + event["id"] + ".ics"
    prefix = PATH.rsplit("/",1)[0]
    tls = ssl.create_default_context(cafile=ROOT / "ca.crt")
    tls.load_cert_chain(ROOT / "tls.crt", ROOT / "tls.key")

    def call(tail="", *, method="PROPFIND", claims=device, expected=207, body=None, headers=None, org=ORG):
        url = prefix + "/dav/" + tail
        req = Request(url, data=body, method=method, headers={"Depth":"1","Authorization":"Bearer " + proof(org, ACTOR, **claims),**(headers or {})})
        try:
            response = urlopen(req, context=tls, timeout=10)
        except HTTPError as error:
            response = error
        with response:
            assert response.status==expected,(response.status,expected,response.read())
            content = response.read().decode()
            if expected == 207:
                assert ElementTree.fromstring(content).tag == "{DAV:}multistatus"
            return content, response.headers

    discovery, _ = call()
    assert "/dav/caldav/principal/" in discovery
    home, _ = call("calendars/")
    assert "/dav/caldav/calendars/personal/" in home
    ics, headers = call(path, method="GET",expected=200)
    assert event["id"] in ics
    call(path, method="GET",expected=304,headers={"If-None-Match":headers["ETag"]})
    call(path, method="GET",expected=404,claims=dict(device_protocol="caldav",device_books=[str(uuid4())]))
    call(path, method="GET",expected=401,claims={})
    call(path, method="GET",expected=403,org="different-organization")
    call(path, method="GET",expected=401,claims=dict(device_protocol="carddav",device_books=["personal"]))
    body = ('<C:calendar-multiget xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">'
            '<D:prop><D:getetag/><C:calendar-data/></D:prop><D:href>/dav/caldav/' + path + '</D:href></C:calendar-multiget>').encode()
    content, _ = call("calendars/personal/",method="REPORT",body=body)
    assert "BEGIN:VCALENDAR" in content and event["id"] in content
    resource = "calendars/personal/client-created.ics"
    payload = ("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\n"
               "UID:caldav-write@example.test\r\nDTSTAMP:20261207T120000Z\r\n"
               "SUMMARY:DAV creation\r\nDTSTART;VALUE=DATE:20261208\r\nDTEND;VALUE=DATE:20261209\r\n"
               "END:VEVENT\r\nEND:VCALENDAR\r\n").encode()
    create_headers = {"If-None-Match":"*"}
    call(resource,method="PUT",body=payload,expected=428)
    call(resource,method="PUT",body=payload,expected=201,headers=create_headers)
    call(resource,method="PUT",body=payload,expected=412,headers=create_headers)
    call("calendars/personal/duplicate.ics",method="PUT",body=payload,expected=409,headers=create_headers)
    ics, headers = call(resource,method="GET",expected=200)
    assert "SUMMARY:DAV creation" in ics and "UID:caldav-write@example.test" in ics
    original = headers["ETag"]
    matching = {"If-Match":original}
    call(resource,method="PUT",body=payload.replace(b"DAV creation",b"DAV update").replace(b"caldav-write",b"other-uid"),
         expected=412,headers=matching)
    updated = payload.replace(b"DAV creation",b"DAV update")
    # Simultaneous writes may share the original precondition; exactly one may commit.
    def contender(attempt):
        call(resource,method="PUT",body=updated,expected=attempt,headers=matching)
    def compete(_):
        try:
            contender(204)
            return 204
        except AssertionError as error:
            assert error.args[0][0] == 412, error
            return 412
    with ThreadPoolExecutor(max_workers=2) as workers:
        assert sorted(workers.map(compete,range(2)))==[204,412]
    new_ics, headers = call(resource,method="GET",expected=200)
    assert "SUMMARY:DAV update" in new_ics and headers["ETag"] != original
    call(resource,method="DELETE",headers=matching,expected=412)
    native, = request(query=RANGE+"&q=DAV+update")
    request(dict(operation="update",id=native["id"],revision=native["revision"],
        details={**native["details"],"title":"Native edit after DAV write"}),revision=native["revision"])
    call(resource,method="DELETE",headers={"If-Match":headers["ETag"]},expected=412)
    new_ics, headers = call(resource,method="GET",expected=200)
    assert "SUMMARY:Native edit after DAV write" in new_ics
    call(resource,method="DELETE",headers={"If-Match":headers["ETag"]},expected=204)
    call(resource,method="GET",expected=404)
    print("PASS CalDAV create, conditional update and delete, duplicate UID denial, concurrent writes and stale native-edit ETags")
    print("PASS direct scoped CalDAV discovery, multiget, stable ETags, credential-purpose and tenant rejection")


def dav(tail, *, actor=ACTOR, books=("personal",), method="PROPFIND", expected=207, body=None, headers=None, org=ORG):
    """Send one CalDAV request with a device credential; expected=None returns the status."""
    tls = ssl.create_default_context(cafile=ROOT / "ca.crt")
    tls.load_cert_chain(ROOT / "tls.crt", ROOT / "tls.key")
    claims = dict(device_protocol="caldav", device_books=list(books))
    req = Request(PATH.rsplit("/", 1)[0] + "/dav/" + tail, data=body, method=method, headers={
        "Depth": "1", "Authorization": "Bearer " + proof(org, actor, **claims), **(headers or {})})
    try:
        response = urlopen(req, context=tls, timeout=10)
    except HTTPError as error:
        response = error
    with response:
        content = response.read().decode()
        if expected is None:
            return response.status
        assert response.status == expected, (method, tail, actor, response.status, expected, content)
        return content, response.headers


def vevent(uid, summary, extra=""):
    return ("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\n"
            f"UID:{uid}\r\nDTSTAMP:20261207T120000Z\r\nSUMMARY:{summary}\r\n"
            "DTSTART;VALUE=DATE:20261209\r\nDTEND;VALUE=DATE:20261210\r\n" + extra +
            "END:VEVENT\r\nEND:VCALENDAR\r\n").encode()


def privileges(content):
    """Return the current-user-privilege-set of the collection in a PROPFIND response."""
    start = content.index("<current-user-privilege-set>")
    return content[start:content.index("</current-user-privilege-set>", start)]


def caldav_shared():
    calendar_id = str(uuid4())
    request(dict(id=calendar_id, name="CalDAV shared fixture", color="#23716c"), path="calendars", key=calendar_id)
    books, home = (calendar_id,), f"calendars/{calendar_id}/"
    revision = [0]

    def share(level):
        request(dict(revision=revision[0], grant=dict(calendarId=calendar_id, granteeId=OTHER, access=level)),
                path="shares", revision=revision[0])
        revision[0] += 1

    def owner(tail="", **options):
        return dav(home + tail, books=books, **options)

    def other(tail="", **options):
        return dav(home + tail, actor=OTHER, books=books, **options)

    def tag(tail, who=owner):
        return {"If-Match": who(tail, method="GET", expected=200)[1]["ETag"]}

    def stored(title):
        return request(query=RANGE + "&calendarId=" + calendar_id + "&q=" + title.replace(" ", "+"))

    create = {"If-None-Match": "*"}
    owner("seed.ics", method="PUT", body=vevent("shared-seed@example.test", "Shared seed"), expected=201, headers=create)
    seed_tag = tag("seed.ics")
    assert "<write/>" in privileges(owner(method="PROPFIND")[0])

    # Ungranted, availability, limited and full actors cannot write; full can read but sees no write privilege.
    for level in (None, "availability", "limited", "full"):
        if level:
            share(level)
        if level == "full":
            assert "<write/>" not in privileges(other(method="PROPFIND")[0])
            assert tag("seed.ics", other) == seed_tag
        else:
            other(method="PROPFIND", expected=403)
        other("denied.ics", method="PUT", body=vevent("denied@example.test", "Denied"), expected=403, headers=create)
        other("seed.ics", method="PUT", body=vevent("shared-seed@example.test", "Denied update"), expected=403,
              headers=seed_tag)
        other("seed.ics", method="DELETE", expected=403, headers=seed_tag)
    assert tag("seed.ics") == seed_tag and not stored("Denied")
    print("PASS CalDAV writes denied to ungranted, availability, limited and full grants without changing the event")

    share("editor")
    assert "<write/>" in privileges(other(method="PROPFIND")[0])
    other("editor.ics", method="PUT", body=vevent("editor@example.test", "Editor created"), expected=201, headers=create)
    created, = stored("Editor created")
    write("caldav-shared-event", created["id"])
    assert "SUMMARY:Editor created" in owner("editor.ics", method="GET", expected=200)[0]
    first = tag("editor.ics", other)
    other("editor.ics", method="PUT", body=vevent("editor@example.test", "Editor updated"), expected=412,
          headers={"If-Match": '"stale"'})
    other("editor.ics", method="PUT", body=vevent("editor@example.test", "Editor updated"), expected=204, headers=first)
    assert stored("Editor updated") and not stored("Editor created")
    other("editor.ics", method="DELETE", expected=412, headers=first)
    other("editor.ics", method="DELETE", expected=204, headers=tag("editor.ics", other))
    assert not stored("Editor updated")
    owner("editor.ics", method="GET", expected=404)
    print("PASS CalDAV editor create, conditional update and delete stored under the calendar owner, stale ETag denial")

    other("private.ics", method="PUT", body=vevent("private@example.test", "Editor private", "CLASS:PRIVATE\r\n"),
          expected=403, headers=create)
    other("invite.ics", method="PUT", expected=403, headers=create, body=vevent(
        "invite@example.test", "Editor invite", "ATTENDEE;ROLE=REQ-PARTICIPANT:mailto:friend@example.test\r\n"))
    assert not stored("Editor private") and not stored("Editor invite")
    other("seed.ics", method="PUT", expected=412, headers=tag("seed.ics", other), body=vevent(
        "shared-seed@example.test", "Shared seed", "ATTENDEE;ROLE=REQ-PARTICIPANT:mailto:friend@example.test\r\n"))
    other("seed.ics", method="PUT", expected=204, headers=tag("seed.ics", other),
          body=vevent("shared-seed@example.test", "Shared seed kept", "CLASS:PRIVATE\r\n"))
    kept, = stored("Shared seed kept")
    assert kept["details"]["visibility"] == {"kind": "default"}
    custom = request(dict(operation="create", details={**DETAILS, "title": "Custom shared", "calendarId": calendar_id,
                     "visibility": {"kind": "custom", "actors": [OTHER]}}))
    other(custom["id"] + ".ics", method="PUT", expected=204, headers=tag(custom["id"] + ".ics", other),
          body=vevent(custom["id"] + "@calendar.fuzzypeanut", "Custom shared edited"))
    edited, = stored("Custom shared edited")
    assert edited["details"]["visibility"] == {"kind": "custom", "actors": [OTHER]}
    print("PASS CalDAV non-owner creates keep default visibility and updates preserve the owner's visibility")

    reminded = request(dict(operation="create", details={**DETAILS, "title": "Reminded shared",
                       "calendarId": calendar_id, "reminders": [15]}))
    owner("invited.ics", method="PUT", expected=201, headers=create, body=vevent(
        "invited@example.test", "Invited shared", "ATTENDEE;ROLE=REQ-PARTICIPANT:mailto:friend@example.test\r\n"))
    owner("exception.ics", method="PUT", expected=201, headers=create, body=(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:exception@example.test\r\nDTSTAMP:20261207T120000Z\r\n"
        "SUMMARY:Series shared\r\nDTSTART;VALUE=DATE:20261208\r\nDTEND;VALUE=DATE:20261209\r\n"
        "RRULE:FREQ=DAILY;COUNT=3\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:exception@example.test\r\n"
        "DTSTAMP:20261207T120000Z\r\nRECURRENCE-ID;VALUE=DATE:20261209\r\nSUMMARY:Private exception\r\n"
        "CLASS:PRIVATE\r\nDTSTART;VALUE=DATE:20261209\r\nDTEND;VALUE=DATE:20261210\r\nEND:VEVENT\r\n"
        "END:VCALENDAR\r\n").encode())
    hidden = request(dict(operation="create", details={**DETAILS, "title": "Hidden shared",
                     "calendarId": calendar_id, "visibility": {"kind": "private"}}))
    other(hidden["id"] + ".ics", method="GET", expected=404)
    for name, uid, editor_tag in (
        (reminded["id"] + ".ics", reminded["id"] + "@calendar.fuzzypeanut", tag(reminded["id"] + ".ics", other)),
        ("invited.ics", "invited@example.test", tag("invited.ics", other)),
        ("exception.ics", "exception@example.test", tag("exception.ics", other)),
        (hidden["id"] + ".ics", hidden["id"] + "@calendar.fuzzypeanut", tag(hidden["id"] + ".ics")),
    ):
        before = owner(name, method="GET", expected=200)[0]
        other(name, method="PUT", body=vevent(uid, "Overwritten by editor"), expected=412, headers=editor_tag)
        other(name, method="DELETE", expected=412, headers=editor_tag)
        assert owner(name, method="GET", expected=200)[0] == before
    assert stored("Reminded shared")[0]["details"]["reminders"] == [15]
    assert "SUMMARY:Private exception" in owner("exception.ics", method="GET", expected=200)[0]
    print("PASS CalDAV editors cannot replace or delete events with attendees, reminders, private exceptions or private details")

    shared_tag = tag("seed.ics")
    assert tag("seed.ics", other) == shared_tag
    racers = [(owner, "Owner race"), (other, "Editor race")]
    with ThreadPoolExecutor(max_workers=2) as workers:
        outcomes = list(workers.map(lambda racer: racer[0]("seed.ics", method="PUT", expected=None, headers=shared_tag,
                                    body=vevent("shared-seed@example.test", racer[1])), racers))
    assert sorted(outcomes) == [204, 412], outcomes
    winner = racers[outcomes.index(204)][1]
    assert len(stored(winner)) == 1 and not stored(racers[outcomes.index(412)][1])
    print("PASS concurrent owner and editor CalDAV writes with one ETag commit exactly once")

    share("manager")
    assert "<write/>" in privileges(other(method="PROPFIND")[0])
    other("seed.ics", method="PUT", body=vevent("shared-seed@example.test", "Manager updated"), expected=204,
          headers=tag("seed.ics", other))
    other("manager.ics", method="PUT", body=vevent("manager@example.test", "Manager created"), expected=201,
          headers=create)
    other("manager.ics", method="DELETE", expected=204, headers=tag("manager.ics", other))
    assert stored("Manager updated") and not stored("Manager created")
    print("PASS CalDAV manager create, update and delete")

    current = tag("seed.ics", other)
    share(None)
    other("seed.ics", method="PUT", body=vevent("shared-seed@example.test", "After revoke"), expected=403,
          headers=current)
    other("revoked.ics", method="PUT", body=vevent("revoked@example.test", "After revoke"), expected=403, headers=create)
    dav(home + "seed.ics", actor=OTHER, books=books, org="different-organization", method="PUT",
        body=vevent("shared-seed@example.test", "After revoke"), expected=403, headers=current)
    dav(home + "seed.ics", actor=OTHER, books=("personal",), method="PUT",
        body=vevent("shared-seed@example.test", "After revoke"), expected=404, headers=current)
    assert not stored("After revoke") and stored("Manager updated")
    print("PASS revoked, cross-organization and unscoped CalDAV writes are denied on the next request")


def caldav_group_write():
    calendar_id = str(uuid4())
    request(dict(id=calendar_id, name="CalDAV group fixture", color="#23716c"), path="calendars", key=calendar_id)
    request(dict(revision=0, grant=dict(calendarId=calendar_id, groupId="calendar-team", access="editor")),
            path="shares", revision=0)
    home = f"calendars/{calendar_id}/"
    dav(home + "group.ics", actor=OTHER, books=(calendar_id,), method="PUT", expected=201,
        headers={"If-None-Match": "*"}, body=vevent("group-write@example.test", "Group editor created"))
    assert "SUMMARY:Group editor created" in dav(home + "group.ics", books=(calendar_id,), method="GET",
                                                 expected=200)[0]
    write("caldav-group-calendar", calendar_id)
    print("PASS group-derived editor CalDAV write with live Authorization")


def caldav_group_withdrawn():
    calendar_id = (ROOT / "caldav-group-calendar").read_text()
    home, books = f"calendars/{calendar_id}/", (calendar_id,)
    content, headers = dav(home + "group.ics", books=books, method="GET", expected=200)
    dav(home + "group.ics", actor=OTHER, books=books, method="PUT", expected=403,
        headers={"If-Match": headers["ETag"]}, body=vevent("group-write@example.test", "Group withdrawn"))
    dav(home + "group.ics", actor=OTHER, books=books, method="DELETE", expected=403,
        headers={"If-Match": headers["ETag"]})
    assert dav(home + "group.ics", books=books, method="GET", expected=200)[0] == content
    print("PASS group membership withdrawal denies the next CalDAV write")


def group_sharing():
    calendar = dict(id=str(uuid4()), name="Group fixture", color="#23716c")
    request(calendar, path="calendars", key=calendar["id"])
    recipients = request(dict(calendarId=calendar["id"], query="Calendar"), path="shares/recipients")["items"]
    assert {(item["id"], item["displayName"]) for item in recipients} == {
        (OTHER, "Calendar recipient"), ("calendar-team", "Calendar team")}
    request(dict(calendarId=calendar["id"], query="Calendar"), path="shares/recipients", actor=OTHER, expected=403)
    detail = {**DETAILS, "calendarId": calendar["id"], "title": "Group-only lunch"}
    event = request(dict(operation="create", details=detail))
    assert request(actor=OTHER, query=RANGE + "&q=Group-only") == []
    payload = dict(revision=0, grant=dict(calendarId=calendar["id"], groupId="calendar-team", access="limited"))
    request(payload, path="shares", revision=0)
    assert request(actor=OTHER, query=RANGE + "&q=Group-only")[0]["details"]["description"] == ""
    assert request(path="calendars", actor=OTHER)[0]["access"] == "limited"
    assert request(path="shares", query="?calendarId=" + calendar["id"])["grants"][0]["groupId"] == "calendar-team"
    request(dict(revision=1, grant={**payload["grant"], "groupId":"unapproved"}), path="shares", revision=1, expected=403)
    write("group-event", event["id"])
    print("PASS approved group grants and privacy projection with live Authorization")


def group_withdrawn():
    assert request(actor=OTHER, query=RANGE + "&q=Group-only") == []
    assert not request(path="calendars", actor=OTHER)
    event = (ROOT / "group-event").read_text()
    request(dict(operation="delete", id=event, revision=1), revision=1)
    print("PASS Organization membership withdrawal removes Calendar access on the next check")


def measure(expected_count=301):
    baseline = request()
    assert len(baseline) == expected_count, len(baseline)
    deadline = time.monotonic() + 30

    def client():
        samples = []
        while time.monotonic() < deadline:
            started = time.perf_counter()
            rows = request()
            samples.append((time.perf_counter() - started) * 1000)
            assert rows == baseline
        return samples

    with ThreadPoolExecutor(max_workers=8) as pool:
        times = sorted(elapsed for results in pool.map(lambda _: client(), range(8)) for elapsed in results)
    percentiles = [round(times[int((len(times) - 1) * pct)], 1) for pct in (.50, .95, .99)]
    print(f"MEASURE Calendar HTTPS, 8 clients, 30 seconds, {len(times)} requests, "
          f"{expected_count} matching events, p50/p95/p99 {percentiles} ms, max {times[-1]:.1f} ms, zero mismatched responses")


def week_of(day):
    start = datetime.fromisoformat(day)
    end = (start + timedelta(days=5)).date().isoformat()
    return f"?start={day}T00:00:00Z&end={end}T00:00:00Z&startDate={day}&endDate={end}"


def collaboration_create():
    # Invitations to events that have ended are not listed, so these lie ahead.
    day, after = ((datetime.now(timezone.utc) + timedelta(days=n)).date().isoformat() for n in (30, 31))
    week = week_of(day)
    calendar = dict(id=str(uuid4()), name="Collaboration fixture", color="#23716c")
    request(calendar, path="calendars", key=calendar["id"])
    request(dict(revision=0, grant=dict(calendarId=calendar["id"], granteeId=OTHER, access="editor")),
            path="shares", revision=0)
    details = {**DETAILS, "calendarId": calendar["id"], "visibility": {"kind":"private"},
               "when": dict(kind="allDay", start=day, end=after),
               "attendees":[{"email":"recipient@example.test","accountId":OTHER,"role":"required"},
                            {"email":"external@example.test","role":"optional"}],
               "reminders":[5,30]}
    event = request(dict(operation="create", details=details))
    expected = request(path="invitations", actor=OTHER)
    assert len(expected) == 1 and expected[0]["title"] == "Private event"
    assert expected[0]["role"] == "required" and expected[0]["response"] == "awaitingResponse"
    assert "Confidential" not in json.dumps(expected) and "example.test" not in json.dumps(expected)
    shared = request(actor=OTHER, query=week+"&calendarId="+calendar["id"])
    assert len(shared) == 1 and shared[0]["details"]["title"] == "Busy"
    assert "attendees" not in shared[0]["details"] and "reminders" not in shared[0]["details"]
    assert request(path="availability", actor=OTHER, query=week+"&calendarId="+calendar["id"]) == [
        {"kind":"allDay","start":day,"end":after}]
    request(path="availability", actor=OTHER, query=week+"&calendarId="+str(uuid4()), expected=403)
    response = dict(eventId=event["id"], eventRevision=1, response="accepted")
    request(response, path="invitations", expected=403)
    request(response, path="invitations", actor=OTHER, org="different-organization", expected=403)
    key = str(uuid4())
    for _ in range(2):
        assert request(response, path="invitations", actor=OTHER, key=key) == {"response":"accepted"}
    request({**response,"response":"tentative"}, path="invitations", actor=OTHER, key=key, expected=409)
    write("collaboration-event", {"event":event,"details":details})


def collaboration_after_restart():
    saved = json.loads((ROOT/"collaboration-event").read_text())
    event, details = saved["event"], saved["details"]
    roster = request(path="invitations", query="?eventId="+event["id"])
    assert roster == {"responses":{OTHER:"accepted"},"emailDelivery":"unavailable"}
    day = details["when"]["start"]
    owned = request(query=week_of(day)+"&calendarId="+details["calendarId"])[0]
    assert owned["details"]["reminders"] == [5,30] and owned["details"]["attendees"] == details["attendees"]
    request(dict(operation="update", id=event["id"], revision=1, details=details), revision=1)
    assert request(path="invitations", actor=OTHER)[0]["response"] == "awaitingResponse"
    for response in ("tentative","declined"):
        request(dict(eventId=event["id"], eventRevision=2, response=response), path="invitations", actor=OTHER)
        assert request(path="invitations", actor=OTHER)[0]["response"] == response
    request(dict(operation="delete", id=event["id"], revision=2), revision=2)
    assert request(path="invitations", actor=OTHER) == []
    series_details = {**details, "repeat":{"frequency":"daily","interval":1,"end":{"kind":"count","count":2}}}
    series = request(dict(operation="create", details=series_details))
    variant = {**details, "attendees":[]}
    request(dict(operation="update", id=series["id"], revision=1, scope="occurrence", occurrence=day,
                 details=variant), revision=1, expected=400)
    request(dict(operation="delete", id=series["id"], revision=1), revision=1)
    print("PASS attendee and reminder persistence, recipient-only RSVP and replay, private redaction, revision reset and cancellation")


def mail_scheduling():
    details = {**DETAILS, "visibility":{"kind":"private"},
               "attendees":[{"email":"bob@example.test","role":"required"},{"email":"carol@example.test","role":"optional"}]}
    event = request(dict(operation="create", details=details))
    account = str(uuid4())
    setup = dict(eventId=event["id"],revision=1,accountId=account,address="owner@example.test",method="REQUEST")
    first = request(setup,path="mail-scheduling")["operations"]
    assert request(setup,path="mail-scheduling")["operations"] == first
    assert len(first)==2
    for envelope in first:
        assert len(envelope["recipients"])==1
        assert "SUMMARY:Private event" in envelope["calendar"]
        assert DETAILS["description"] not in envelope["calendar"]
        assert envelope["calendar"].count("ATTENDEE;")==1
        assert all(email not in envelope["calendar"] for email in {"bob@example.test","carol@example.test"}-set(envelope["recipients"]))
    request(setup,path="mail-scheduling",actor=OTHER,expected=403)
    assert request(path="mail-replies")=={"after":"0"}
    now=datetime.now(timezone.utc)
    reply=dict(cursor="1",accountId=account,organizer=setup["address"],uid=event["id"]+"@calendar.fuzzypeanut",
        recurrenceId=None,sequence=1,dtstamp=now.strftime("%Y%m%dT%H%M%SZ"),attendee="bob@example.test",
        partstat="ACCEPTED",receivedAt=now.isoformat(),assurance="unverified-email")
    assert request(dict(after="0",next="1",items=[reply]),path="mail-replies")["applied"]==1
    assert request(dict(after="0",next="1",items=[reply]),path="mail-replies")["applied"]==0
    invalid=[
        {**reply,"cursor":"2","dtstamp":(now-timedelta(days=1)).strftime("%Y%m%dT%H%M%SZ"),"partstat":"DECLINED"},
        {**reply,"cursor":"3","accountId":str(uuid4()),"attendee":"carol@example.test"},
        {**reply,"cursor":"4","sequence":2,"attendee":"carol@example.test"},
        {**reply,"cursor":"5","recurrenceId":{"value":"20261208","tzid":None},"attendee":"carol@example.test"},
    ]
    assert request(dict(after="1",next="5",items=invalid),path="mail-replies")["applied"]==0
    assert request(path="mail-replies")=={"after":"5"}
    roster=request(path="mail-scheduling",query="?eventId="+event["id"])
    assert roster["responses"]==[dict(attendee="bob@example.test",response="accepted",occurrence="",provenance="unverified-email")]
    assert request(query=RANGE+"&q=Private+fixture")[-1]["details"]["description"]==DETAILS["description"]
    request(dict(operation="update",id=event["id"],revision=1,details=details),revision=1)
    updated=request({**setup,"revision":2},path="mail-scheduling")["operations"]
    assert {row["operationId"] for row in updated}.isdisjoint(row["operationId"] for row in first)
    cancelled=request({**setup,"revision":2,"method":"CANCEL"},path="mail-scheduling")["operations"]
    assert all(row["method"]=="CANCEL" and "STATUS:CANCELLED" in row["calendar"]
               and "SUMMARY:Cancelled event" in row["calendar"] and "SEQUENCE:3" in row["calendar"]
               and "DTSTART" not in row["calendar"] for row in cancelled)
    repeating={**details,"repeat":{"frequency":"daily","interval":1,"end":{"kind":"count","count":2}}}
    series=request(dict(operation="create",details=repeating))
    request(dict(operation="delete",id=series["id"],revision=1,scope="occurrence",occurrence="2026-12-09"),revision=1)
    dispatched=request({**setup,"eventId":series["id"],"revision":2},path="mail-scheduling")["operations"]
    assert all("EXDATE;VALUE=DATE:20261209" in row["calendar"] for row in dispatched)
    now=datetime.now(timezone.utc)
    occurrence={**reply,"uid":series["id"]+"@calendar.fuzzypeanut","sequence":2,
                "dtstamp":now.strftime("%Y%m%dT%H%M%SZ"),"receivedAt":now.isoformat(),
                "cursor":"6","recurrenceId":{"value":"20261208","tzid":None}}
    removed={**occurrence,"cursor":"7","recurrenceId":{"value":"20261209","tzid":None}}
    assert request(dict(after="5",next="7",items=[occurrence,removed]),path="mail-replies")["applied"]==1
    assert request(path="mail-scheduling",query="?eventId="+series["id"])["responses"]==[
        dict(attendee="bob@example.test",response="accepted",occurrence="2026-12-08",provenance="unverified-email")]
    print("PASS Mail operation persistence and replay, recipient privacy, unverified RSVP and cursor validation, organizer revisions and cancellation")


def hostile():
    """Many expensive requests at once, over the full calendar that run-service.sh makes."""
    book = "00000000-0000-4000-8000-00000000beef"
    tls = ssl.create_default_context(cafile=ROOT / "ca.crt")
    tls.load_cert_chain(ROOT / "tls.crt", ROOT / "tls.key")
    home = PATH.rsplit("/", 1)[0] + "/dav/calendars/" + book + "/"
    query = b'<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">'
    events = b"".join(vevent(f"hostile-{n}@example.test", "x" * 250).split(b"VERSION:2.0\r\n")[1].removesuffix(b"END:VCALENDAR\r\n")
                      for n in range(490))
    kinds = {
        "read everything": ("REPORT", home, query + b"<D:prop><D:getetag/><C:calendar-data/></D:prop></C:calendar-query>"),
        "junk XML": ("REPORT", home, query + b"<D:prop>" * 100 + b"x" * 60_000),
        "many events in a resource": ("PUT", home + "hostile.ics", b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\n" + events + b"END:VCALENDAR\r\n"),
        "list everything": ("GET", PATH + RANGE + "&calendarId=" + book, None),
    }

    def call(kind):
        method, url, body = kinds[kind]
        claims = {} if method == "GET" else dict(device_protocol="caldav", device_books=[book])
        headers = {"Depth": "1", "Authorization": "Bearer " + proof(ORG, ACTOR, **claims)}
        if method == "PUT":
            headers["If-None-Match"] = "*"
        try:
            response = urlopen(Request(url, data=body, method=method, headers=headers), context=tls, timeout=90)
        except HTTPError as error:
            response = error
        except URLError as error:
            # Calendar refuses a body above its limit without reading it, which can end the transfer before the answer
            # is read. run-service.sh checks that Calendar is still running.
            if method != "PUT" or not isinstance(error.reason, (BrokenPipeError, ConnectionResetError)):
                raise
            return kind, 413
        with response:
            response.read()
            return kind, response.status

    with ThreadPoolExecutor(48) as pool:
        answers = Counter(pool.map(call, list(kinds) * 36))
    print("MEASURED 144 hostile requests, 48 at once:", dict(answers), flush=True)
    # A proof that waited for longer than its 5 seconds gives 401.
    assert {status for _, status in answers} <= {200, 207, 400, 401, 413, 422, 503}, answers
    for kind in kinds:
        assert any(name == kind and status not in (401, 503) for name, status in answers), (kind, answers)
    dav("calendars/")
    assert request(path="calendars")
    print("PASS 144 expensive requests, 48 at once, are answered or refused, and Calendar works afterwards")


if __name__ == "__main__":
    {"prepare": prepare, "changes": changes, "two-deployments": lambda: two_deployments(sys.argv[2]), "after-restart": after_restart, "measure": measure, "measure-recurrence": lambda: measure(471), "increment-two": increment_two, "interchange": interchange, "provider-replay": provider_replay, "subscription-setup": lambda: subscription_setup(sys.argv[2]), "subscriptions": subscriptions, "subscription-access": lambda: subscription_access(sys.argv[2]), "caldav": caldav, "caldav-shared": caldav_shared, "hostile": hostile, "caldav-group-write": caldav_group_write, "caldav-group-withdrawn": caldav_group_withdrawn, "legacy-event": legacy_event, "group-sharing": group_sharing, "group-withdrawn": group_withdrawn, "mail-scheduling": mail_scheduling, "collaboration-create": collaboration_create, "collaboration-after-restart": collaboration_after_restart}[sys.argv[1]]()
