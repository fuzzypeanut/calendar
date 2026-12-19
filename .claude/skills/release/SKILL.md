---
name: release
description: Cut a signed release of Calendar by tagging a version, including first-time key and Pages setup, version rules, release notes and post-release checks. Use when the user asks to release, publish, tag or ship a version.
---

# Release

Releases are built and signed by `.github/workflows/release.yml` on GitHub-hosted runners, never on a laptop.
Every step is in `tools/release.sh`; pull requests run the same steps as a dry run and install the result on the
pinned platform. Pushing a tag publishes the image to GHCR, the source tree to GitHub Pages and a public GitHub
release, so confirm with the user before pushing the tag. Nothing is published before the official beta (PRD 0052
D-3): until then no keys, secrets, tags or Pages are set up and only the dry run runs.

## First time only

1. Two keys, both git-ignored; never commit either:
   `bash tools/package.sh keygen --key publisher.key --public-key publisher.pub` (signs packages) and
   `bash tools/package.sh keygen --key index.key --public-key index.pub` (signs the source index).
2. Store them as the repository secrets `FP_PUBLISHER_KEY` and `FP_INDEX_KEY`
   (`gh secret set FP_PUBLISHER_KEY < publisher.key`), then move the private keys to offline storage the user
   controls. Never paste them into chat, issues or logs.
3. Repository settings: Pages deploys from GitHub Actions (or set the variable `FP_SOURCE_URL` to another HTTPS
   address that will serve the workflow's Pages artifact).

## Each release

1. Choose the version (SemVer 2.0.0). Until the beta, Calendar releases are `1.0.0-dev.N` (PRD 0040 D-B), one above
   the last published; later: patch for fixes, minor for compatible features, major for breaking API or
   capability changes. A version can never be reused; the release refuses it.
2. Check the package against the Registry's admission rules: `bash tests/compat.sh` (signed manifest against the
   platform schema) and the Release workflow's `install` jobs, which install it through the Registry.
3. Check `manifest.template.json` `upgrade.from` covers the versions users may have installed, and set its
   `version` to the release, so the next dry runs build above it.
4. Make sure `main` is green, including the Release workflow's `install` jobs, then tag the exact commit:
   `git tag -s vX.Y.Z -m "vX.Y.Z" && git push origin vX.Y.Z` (after the user confirms).
5. Watch the Release workflow (`gh run watch`). It publishes the image with its referrers, signs the package and
   the source (earlier versions stay listed), deploys Pages and creates the GitHub release with the operator
   values (`operator.json`) in its notes.
6. First release only: make the GHCR package public (GitHub → Packages → the image → settings) and set the
   repository variable `FP_RELEASE_ENABLED` to `true`, so the weekly run re-signs the index before it expires.
7. Edit the release notes: new permissions (operators must re-approve), migrations, upgrade strategy, known issues.

## If the release workflow fails

Fix the cause on `main`, then release a new version. Do not move or reuse a tag that has published artifacts.
Delete a tag only if nothing was published from it. Key rotation: README, "Rotating keys".
