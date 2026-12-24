"""Stage an unsigned Calendar candidate for the operator's manifest signer."""
import argparse
import hashlib
import json
from pathlib import Path
import re

SOURCE = Path(__file__).resolve().parent


def digest(content):
    return hashlib.sha256(content).hexdigest()


def stage(blob_directory, content):
    name = digest(content)
    path = blob_directory / name
    if path.exists():
        if path.read_bytes() != content:
            raise ValueError(f"Existing blob has different content: {name}")
    else:
        with path.open("xb") as stream:
            stream.write(content)
    return f"sha256:{name}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", help="Approved OCI repository and staged sha256 digest")
    parser.add_argument("frontend", type=Path, help="Exact built main.js")
    parser.add_argument("--frontend-notices", type=Path, help="Generated browser notices for a release candidate")
    parser.add_argument("blobs", type=Path, help="Isolated package staging directory")
    parser.add_argument("key_id", help="Approved Calendar development publisher key ID")
    parser.add_argument("--contacts-contract", type=Path,
                        default=SOURCE.parent / "contacts-starter" / "contact-suggestions.openapi.json")
    args = parser.parse_args()
    match = re.fullmatch(r"([a-z0-9.:-]+/[a-z0-9._/-]+)@sha256:([a-f0-9]{64})", args.image)
    if not match or not re.fullmatch(r"[a-zA-Z0-9._-]+", args.key_id):
        parser.error("An explicit repository, sha256 digest and publisher key ID are required")
    repository, image_digest = match.groups()
    image = args.blobs / image_digest
    if not image.is_file() or digest(image.read_bytes()) != image_digest:
        parser.error("Stage the exact OCI manifest or index before preparing the Calendar candidate")
    manifest = json.loads((SOURCE / "manifest.template.json").read_text())
    manifest["services"][0]["image"] = {"repository": repository, "digest": f"sha256:{image_digest}"}
    manifest["frontend"]["assets"][0]["digest"] = stage(args.blobs, args.frontend.read_bytes())
    if args.frontend_notices:
        from tools.package import FRONTEND_NOTICES, verify_frontend
        verify_frontend(args.frontend_notices)
        manifest["frontend"]["assets"].extend(
            {"path": "/" + name, "digest": stage(args.blobs, (args.frontend_notices / name).read_bytes())}
            for name in FRONTEND_NOTICES)
    manifest["capabilities"]["consumed"][0]["contract"]["digest"] = stage(
        args.blobs, args.contacts_contract.read_bytes()
    )
    manifest["capabilities"]["consumed"][1]["contract"]["digest"] = stage(
        args.blobs, (SOURCE / "mail-scheduling.openapi.json").read_bytes()
    )
    contract = stage(args.blobs, (SOURCE / "calendar.openapi.yaml").read_bytes())
    for route in manifest["registrations"]["routes"]:
        route["contract"]["digest"] = contract
    # CalDAV is served by the personal route, so its capability names the route's contract.
    manifest["capabilities"]["provided"][0]["contract"]["digest"] = manifest["registrations"]["routes"][0]["contract"]["digest"]
    manifest["integrity"] = {"keyId": args.key_id}
    # The template and substitutions contain ASCII keys and values, booleans
    # and bounded integers, so this representation is canonical for these inputs.
    print(json.dumps(manifest, separators=(",", ":"), sort_keys=True, ensure_ascii=True), end="")


if __name__ == "__main__":
    main()
