# Calendar: agent and contributor instructions

Calendar is a FuzzyPeanut native application: a Rust service that owns personal and shared events, calendars,
invitations, subscriptions and CalDAV access in its PostgreSQL database, and a Svelte 5 module mounted by the
Shell. It requires Contacts (a required manifest dependency). The core platform (Identity, Authorization,
Audit, Registry, Gateway, Shell, the SDKs and the design system) lives in the
[platform repository](https://github.com/fuzzypeanut/fuzzypeanut). Read the platform's AGENTS.md,
SPECIFICATION.md and docs/security.md before changing behavior. They bind this repository too.

- Never weaken a security property to make a test pass: Authorization checks on every request, organization
  and actor scoping, revision checks in the write transaction, metadata-only append-only audit, pinned
  subscription egress without redirects or proxies, CalDAV credentials limited to selected calendars, the
  Shell CSP.
- Public contracts and data ownership do not change in this repository without the matching platform
  change. No platform source is copied in: the SDK and design system are pinned to the platform commit in
  `compat/suite.json`, and `tests/compat.sh` fetches that platform for the tests.
- This repository is the sole authoritative implementation under PRD 0052. All application changes and application-specific tests land here only; the former internal platform copy is frozen pending removal (R-7). Platform integration consumes signed standalone artifacts through the plugin ecosystem. Do not mirror changes into the platform.
- PRDs for Calendar are in `prds/` ([index](prds/README.md)). PRDs for the platform or several applications, the shared numbering
  and the execution order are in the platform repository.
- Migrations are forward-only and run with the migration role; the runtime role cannot change the schema.
- Everything runs in pinned containers: `docker build .`, `docker build -f Web.Dockerfile .`,
  `bash tests/compat.sh`, `bash tools/licenses.sh`. Never claim a check passed that you did not run.
- Releases: every step is in `tools/release.sh`, run by `.github/workflows/release.yml` as a dry run with
  test-only keys on every change, including the `install` jobs (`tests/install.sh`) that install the result on
  the pinned platform. Nothing is published before the official beta; README "Releasing", skill `release`.
  Add a Trivy exception only with owner approval and an `exp:` date. The binary is built with `cargo auditable`, so
  it embeds its dependency list for scanning; the release fails if Trivy sees no Rust packages.
- Every compatibility bug becomes a regression test under `tests/compat/`, and its counterpart in each
  other repository involved (`compat/README.md`).
- Sign off every commit (`git commit -s`). Apache-2.0; keep `THIRD_PARTY_LICENSES.md` current. Never commit
  secrets, keys, real deployment state or private addresses.
