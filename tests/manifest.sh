#!/usr/bin/env bash
# Build a throwaway Calendar manifest from the current sources, validate it against the platform schema and check its
# declared relations: Contacts is a required dependency (owner decision 2026-12-12), Contacts lookup and Mail
# scheduling stay optional, and Calendar provides CalDAV through its personal route. The schema comes from the platform. The Contacts
# lookup contract comes from the same standalone pin as the release package.
set -euo pipefail
python=python@sha256:168d3a5d10f2152f8e8d77b6843ac82c22a846cfefeef7afdf9aa630404e82a7
cd "$(dirname "$0")/.."
platform=$(cd "${FP_PLATFORM_DIR:?Set FP_PLATFORM_DIR to a platform checkout, or run bash tests/compat.sh}" && pwd)
dist=${FP_TEST_DIST:?Set FP_TEST_DIST to the built module}
contract=$(mktemp)
trap 'rm -f -- "$contract"' EXIT
bash tools/contacts-contract.sh >"$contract"
docker run --rm --network bridge -v "$PWD:/components/calendar:ro" \
    -v "$contract:/lookup.json:ro" -v "$platform/contracts:/contracts:ro" \
    -v "$dist:/dist:ro" "$python" sh -ec '
    pip install -q --disable-pip-version-check --no-cache-dir --require-hashes -r /components/calendar/tests/manifest-requirements.lock >/dev/null
    work=$(mktemp -d)
    printf "fixture-oci-manifest" > "$work/image"; digest=$(sha256sum "$work/image" | cut -d" " -f1); cp "$work/image" "$work/$digest"
    python -B /components/calendar/package.py "localhost/fuzzypeanut-calendar@sha256:$digest" /dist/main.js "$work" \
        org.fuzzypeanut.fixture-key --contacts-contract /lookup.json > "$work/manifest.json"
    python -B - "$work/manifest.json" <<PY
import json, sys
from jsonschema import Draft202012Validator
schema = json.load(open("/contracts/plugin-manifest.schema.json"))
manifest = json.load(open(sys.argv[1]))
manifest["integrity"]["signature"] = "A" * 86  # The publisher signs these exact bytes; the schema requires a value.
errors = sorted(Draft202012Validator(schema, format_checker=Draft202012Validator.FORMAT_CHECKER).iter_errors(manifest), key=lambda e: e.path)
for error in errors: print("SCHEMA", list(error.path), error.message[:200])
assert not errors
assert manifest["publisher"] == "org.fuzzypeanut" and manifest["id"].startswith("org.fuzzypeanut.") \
    and "org.example" not in json.dumps(manifest), (manifest["publisher"], manifest["id"])  # PRD 0040 R-12
print("PASS Calendar manifest validates against the platform manifest schema")
import pathlib
latest = max(path.name for path in pathlib.Path("/components/calendar/migrations").glob("*.sql"))[:4]
assert [service["migration"]["targetRevision"] for service in manifest["services"]] == [latest], latest
print("PASS the manifest declares the latest migration")
assert manifest["dependencies"] == [{"id": "org.fuzzypeanut.contacts", "range": ">=1.0.0-dev.1 <2.0.0", "optional": False}], manifest["dependencies"]
consumed = {c["id"]: c["optional"] for c in manifest["capabilities"]["consumed"]}
assert consumed == {"org.fuzzypeanut.contacts.lookup": True, "org.fuzzypeanut.mail.scheduling": True}, consumed
route, management = manifest["registrations"]["routes"]
assert route["methods"] == ["GET", "POST", "PUT"], "settings v1 needs PUT on the signed personal route"
assert management == {"id": "administration", "prefix": route["prefix"] + "/admin", "methods": ["GET", "POST"],
                      "permission": manifest["id"] + ".administer", "service": "api", "contract": route["contract"]}
settings = {item["id"]: item for item in manifest["settings"]}
assert settings == {
    "org.fuzzypeanut.calendar.working-hours": {
        "id": "org.fuzzypeanut.calendar.working-hours", "title": "Working hours",
        "description": "Local working hours for event scheduling and availability, in HH:MM-HH:MM format (for example, 09:00-17:00).",
        "levels": ["server", "organization", "personal"], "type": "text", "rule": "override"},
    "org.fuzzypeanut.calendar.current-time-indicator": {
        "id": "org.fuzzypeanut.calendar.current-time-indicator", "title": "Current-time indicator",
        "description": "Show the current time indicator in Calendar.",
        "levels": ["personal"], "type": "boolean"}}
print("PASS Calendar declares working hours at three override levels and its personal time indicator")
assert manifest["permissions"]["requests"] == [{"id": route["permission"], "optional": False},
                                              {"id": management["permission"], "optional": True}]
print("PASS resource administration is optional and bound to a separate permission and nested route")
assert manifest["capabilities"]["provided"] == [{"id": manifest["id"] + ".caldav", "version": "1.0.0", "route": route["id"],
                                                 "contract": route["contract"]}], manifest["capabilities"]["provided"]
print("PASS Calendar requires Contacts, keeps lookup and Mail scheduling optional and provides CalDAV through its route")
# PRD 0042: Create meeting is a contribution to the Contacts point, authorized by the Calendar route permission. It
# adds no dependency or capability edge.
assert manifest["registrations"]["contributions"] == [{"id": "create-meeting",
    "point": "org.fuzzypeanut.contacts.contact-actions", "version": "1.0.0", "handler": "create-meeting",
    "label": "Create meeting", "order": 100, "permission": route["permission"], "context": ["email", "displayName"]}]
print("PASS Calendar contributes Create meeting to contacts contact-actions 1.0.0 with email and displayName only")
PY'
