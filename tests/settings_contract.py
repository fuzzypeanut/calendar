"""Check live Calendar wire samples against settings v1 at the platform pin."""
import json
from pathlib import Path

from jsonschema import Draft202012Validator
from settings import check_settings


contracts = Path("/contracts/settings")
api = json.loads((contracts / "v1.openapi.json").read_text())
check_settings(api, json.loads((contracts / "combining-v1.json").read_text()))
samples = json.loads(Path("/responses.json").read_text())
for name in ("Write", "Snapshot", "Effective", "Diagnosis"):
    schema = {"components": api["components"], "$ref": "#/components/schemas/" + name}
    validator = Draft202012Validator(schema, format_checker=Draft202012Validator.FORMAT_CHECKER)
    assert samples[name]
    for sample in samples[name]:
        validator.validate(sample)
print("PASS live Calendar settings writes, snapshots, effective values and diagnosis conform to settings v1")
