#!/usr/bin/env bash
# Run tools/package.py in the pinned Python container (it needs Python and openssl, nothing from the host).
# Paths are relative to the repository root, e.g.: bash tools/package.sh keygen --key publisher.key --public-key publisher.pub
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
python=python@sha256:168d3a5d10f2152f8e8d77b6843ac82c22a846cfefeef7afdf9aa630404e82a7
exec docker run --rm --network none --user "$(id -u):$(id -g)" -v "$PWD:/src" -w /src "$python" \
    python -B tools/package.py "$@"
