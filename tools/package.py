"""Build, sign and verify this plugin's package. Python standard library plus the openssl CLI.

Run it in the pinned Python container (see tools/package.sh), never with host tools:

  package  --image REPO@sha256:... --frontend main.js [--contract PATH=FILE]... [--frontend-notices DIR] --version X.Y.Z --key KEY
           --key-id ID --out DIR
      Fill the image, version, key ID and every file digest in manifest.template.json from exact build outputs,
      sign the manifest and write DIR/manifest.json plus every referenced file (main.js and the contracts).
      A contract that is not in this repository (the Contacts lookup contract) is given with --contract.
      The root package.py builds the same unsigned manifest for the platform's local installer.
  verify   --package DIR --public-key PUB [--require-frontend-notices]
      Recompute every file digest and verify the manifest signature, as the Registry does at admission.
  keygen   --key KEY --public-key PUB
      Create an Ed25519 key pair (the publisher key or the source index key) and print its raw public key
      (base64url) and fingerprint for operator trust.

Signing follows the plugin manifest contract: Ed25519 over the RFC 8785 (JCS) canonical bytes of the
whole manifest with only integrity.signature omitted, encoded as base64url without padding.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
VERSION = re.compile(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?")


def fail(message):
    sys.exit(f"ERROR: {message}")


def digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


def canonical(manifest: dict) -> bytes:
    """RFC 8785 canonical JSON. Python's sorted, compact, non-ASCII-preserving output equals JCS when
    every key is ASCII and every number is an integer, which this function enforces."""
    def check(value):
        if isinstance(value, dict):
            for key, item in value.items():
                if not key.isascii():
                    fail(f"manifest key {key!r} is not ASCII")
                check(item)
        elif isinstance(value, list):
            for item in value:
                check(item)
        elif isinstance(value, float):
            fail("manifest numbers must be integers")
    unsigned = json.loads(json.dumps(manifest))
    unsigned["integrity"].pop("signature", None)
    check(unsigned)
    return json.dumps(unsigned, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def openssl(*args, data: bytes | None = None) -> bytes:
    return subprocess.run(["openssl", *map(str, args)], input=data, check=True, capture_output=True).stdout


def references(manifest: dict):
    """Every (object, path) whose digest binds a file shipped in the package."""
    for asset in manifest.get("frontend", {}).get("assets", []):
        yield asset
    for route in manifest["registrations"].get("routes", []):
        yield route["contract"]
    for capability in manifest["capabilities"]["provided"] + manifest["capabilities"]["consumed"]:
        yield capability["contract"]
    for event in manifest["events"]["published"] + manifest["events"]["subscribed"]:
        yield event["contract"]


FRONTEND_NOTICES = ("LICENSE", "NOTICE", "THIRD-PARTY-NOTICES.txt", "components.cdx.json", "components.spdx.json")


def verify_frontend(directory):
    """Require the same licensed npm versions in the Vite inventory and the published SPDX document."""
    root = Path(directory)
    for name in FRONTEND_NOTICES:
        path = root / name
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            fail(f"missing frontend notice file {name}")
    for name in ("LICENSE", "NOTICE"):
        if (root / name).read_bytes() != (ROOT / name).read_bytes():
            fail(f"frontend {name} differs from this release")
    inventory = json.loads((root / "components.cdx.json").read_bytes())["components"]
    spdx = json.loads((root / "components.spdx.json").read_bytes())["packages"]
    expected = sorted((p["purl"], p["name"], p["version"], p["licenses"][0]["expression"]) for p in inventory)
    actual = sorted((ref["referenceLocator"], p["name"], p["versionInfo"], p["licenseDeclared"])
                    for p in spdx for ref in p["externalRefs"] if ref["referenceType"] == "purl")
    if not expected or len(spdx) != len(expected) or actual != expected:
        fail("frontend SPDX differs from the Vite inventory")
    notices = (root / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
    # The pinned generator groups identical license texts under one list of users.
    covered = {item for line in notices.splitlines() if line.startswith("Used by: ")
               for item in line.removeprefix("Used by: ").split(", ")}
    for _, name, version, license_id in expected:
        if f"{name} {version}" not in covered or f"  {name} {version}  {license_id}" not in notices:
            fail(f"missing notice for {name} {version}")


def package(args):
    manifest = json.loads((ROOT / "manifest.template.json").read_text(encoding="utf-8"))
    if not VERSION.fullmatch(args.version):
        fail("--version must be a full SemVer 2.0.0 version, e.g. 1.0.0-dev.19")
    repository, _, image_digest = args.image.partition("@")
    if not DIGEST.fullmatch(image_digest) or not re.fullmatch(r"[a-z0-9.:-]+/[a-z0-9._/-]+", repository):
        fail("--image must be REPOSITORY@sha256:<64 hex>, a digest reference, never a tag")
    services = manifest["services"]
    if len(services) != 1:
        fail("this script fills one service image; extend it when you add services")
    services[0]["image"] = {"repository": repository, "digest": image_digest}
    manifest["version"] = args.version
    manifest["integrity"] = {"keyId": args.key_id}

    out = Path(args.out)
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    if ("frontend" in manifest) != bool(args.frontend):
        fail("pass --frontend exactly when manifest.template.json declares a frontend")
    sources = {"/main.js": Path(args.frontend)} if args.frontend else {}
    for contract in args.contract:
        path, _, file = contract.partition("=")
        sources[path] = Path(file)
    if args.frontend_notices:
        verify_frontend(args.frontend_notices)
        for name in FRONTEND_NOTICES:
            path = "/" + name
            manifest["frontend"]["assets"].append({"path": path, "digest": ""})
            sources[path] = Path(args.frontend_notices) / name
    for item in references(manifest):
        source = sources.get(item["path"], ROOT / item["path"].lstrip("/"))
        if not source.is_file():
            fail(f"{item['path']} is referenced by manifest.template.json but {source} does not exist")
        data = source.read_bytes()
        item["digest"] = digest(data)
        target = out / item["path"].lstrip("/")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)

    if "${" in json.dumps(manifest):
        fail("manifest.template.json still holds a ${...} placeholder after packaging")
    with tempfile.NamedTemporaryFile() as payload:
        payload.write(canonical(manifest))
        payload.flush()
        signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", args.key, "-in", payload.name)
    if len(signature) != 64:
        fail("the key is not an Ed25519 private key")
    manifest["integrity"]["signature"] = b64url(signature)
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"PASS packaged {manifest['id']} {manifest['version']} as {digest(canonical(manifest))} in {out}")


def verify(args):
    out = Path(args.package)
    manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
    for item in references(manifest):
        target = out / item["path"].lstrip("/")
        if not target.is_file() or digest(target.read_bytes()) != item["digest"]:
            fail(f"{item['path']} is missing or does not match its digest")
    if args.require_frontend_notices:
        assets = {asset["path"] for asset in manifest["frontend"]["assets"]}
        if not all("/" + name in assets for name in FRONTEND_NOTICES):
            fail("release manifest omits frontend notices")
        verify_frontend(out)
    for service in manifest.get("services", []):
        if not DIGEST.fullmatch(service["image"]["digest"]) or set(service["image"]["digest"][7:]) == {"0"}:
            fail(f"service {service['id']} has no real image digest")
    signature = base64.urlsafe_b64decode(manifest["integrity"]["signature"] + "==")
    with tempfile.TemporaryDirectory() as work:
        payload, sigfile = Path(work, "payload"), Path(work, "signature")
        payload.write_bytes(canonical(manifest))
        sigfile.write_bytes(signature)
        result = subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", args.public_key,
                                 "-in", payload, "-sigfile", sigfile], capture_output=True)
    if result.returncode != 0 or len(signature) != 64:
        fail("the manifest signature does not verify with this public key")
    print(f"PASS verified {manifest['id']} {manifest['version']}: signature and {sum(1 for _ in references(manifest))} file digests")


def keygen(args):
    for path in (args.key, args.public_key):
        if Path(path).exists():
            fail(f"{path} already exists; refusing to overwrite a key")
    old = os.umask(0o077)
    try:
        openssl("genpkey", "-algorithm", "ed25519", "-out", args.key)
    finally:
        os.umask(old)
    openssl("pkey", "-in", args.key, "-pubout", "-out", args.public_key)
    raw = openssl("pkey", "-in", args.key, "-pubout", "-outform", "DER")[-32:]
    print(f"Private key: {args.key} (keep it secret; store it as a repository secret, README \"Releasing\")")
    print(f"Public key:  {args.public_key}")
    print(f"Raw public key (base64url): {b64url(raw)}")
    print(f"Fingerprint (SHA-256 of the raw key): {hashlib.sha256(raw).hexdigest()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    build = commands.add_parser("package")
    build.add_argument("--image", required=True)
    build.add_argument("--frontend", help="the built main.js (Web.Dockerfile, target artifact)")
    build.add_argument("--contract", action="append", default=[], metavar="PATH=FILE",
                       help="a contract file the manifest names by PATH that is not in this repository")
    build.add_argument("--frontend-notices", help="generated license and inventory directory for release builds")
    build.add_argument("--version", required=True)
    build.add_argument("--key", required=True)
    build.add_argument("--key-id", required=True, help="the publisher key ID operators trust")
    build.add_argument("--out", required=True)
    check = commands.add_parser("verify")
    check.add_argument("--package", required=True)
    check.add_argument("--require-frontend-notices", action="store_true", help="verify all signed release notices")
    check.add_argument("--public-key", required=True)
    create = commands.add_parser("keygen")
    create.add_argument("--key", required=True)
    create.add_argument("--public-key", required=True)
    args = parser.parse_args()
    {"package": package, "verify": verify, "keygen": keygen}[args.command](args)


if __name__ == "__main__":
    main()
