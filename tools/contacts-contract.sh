#!/usr/bin/env bash
# Emit the public lookup contract used by both manifest checks and release signing.
set -euo pipefail
cd "$(dirname "$0")/.."
pin=$(jq -er '[.components[] | select(.id == "org.fuzzypeanut.contacts")] | select(length == 1) | .[0] | [.repository,.commit] | @tsv' compat/suite.json)
read -r repository commit <<<"$pin"
[[ "$repository" == https://github.com/fuzzypeanut/contacts && "$commit" =~ ^[0-9a-f]{40}$ ]]
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
git init -q "$work"
git -C "$work" -c transfer.fsckObjects=true fetch -q --depth 1 "$repository" "$commit"
[[ $(git -C "$work" rev-parse 'FETCH_HEAD^{commit}') == "$commit" ]]
git -C "$work" show "$commit:contact-suggestions.openapi.json"
