# Platform compatibility

`suite.json` is the pinned suite manifest: the exact platform Calendar is qualified against, and the exact
releases of other components it is qualified together with (`components`, each
`{"id": ..., "repository": ..., "version": ..., "commit": ...}`). The Rust SDK pin in `Cargo.toml` and the
design-system pin in `Web.Dockerfile` name the same platform commit; move all three together, only in a pull
request whose CI passes.

`bash tests/compat.sh` fetches the pinned platform, builds Calendar with that platform's SDK and design
system, builds the platform's Authorization and Audit, and runs:

- `service`: the Rust unit tests; the storage check (`tests/run-storage.sh`, migrations and range queries in
  network-disabled PostgreSQL); the signed manifest against the platform's manifest schema and the Contacts
  lookup contract (`tests/manifest.sh`); and the service suite (`tests/run-service.sh`), the real Calendar,
  Authorization and Audit services over TLS against PostgreSQL provisioned the way the platform deploys it,
  with sharing, groups, invitations, Mail scheduling, interchange, subscriptions and CalDAV.
- `browser`: the built module in Chromium with the clearly identified test-only Shell request fixture
  (`tests/browser.mjs`, the `browser` target of `Web.Dockerfile`).

CI runs both on every pull request and push on AMD64 and ARM64. `bash tests/compat.sh latest` does the same
against the newest platform (its latest release tag, or `main` until the platform publishes releases); CI runs
it weekly so a platform change that breaks Calendar is reported before a release depends on it.

Calendar requires Contacts, but no suite here runs Contacts: the manifest check reads the Contacts lookup
contract from the pinned standalone Contacts revision, and the service and browser suites use fixtures for Contacts and Mail.
The dependency is enforced by Registry admission, which the signed suites exercise in the platform repository
until Calendar installs from its own releases (PRD 0052 R-6).

Until the platform publishes signed releases (PRD 0040), Authorization, Audit and the deployment fixtures are
built from the platform source at the pinned commit. When releases exist, the suite manifest names released
images instead.

## Every compatibility bug becomes a regression test

When Calendar and the platform (or another component, such as Contacts or Mail) turn out to be incompatible:

1. Add a test under `tests/compat/` that fails on the incompatible combination and passes on the fixed
   one, and name the issue it covers.
2. Add the counterpart test to every other repository involved, so each side keeps the pairing working on
   its own CI.
3. Fix the bug, and move `suite.json` to the combination that now passes.

Each `tests/compat/*.sh` runs from the repository root with `FP_PLATFORM_DIR` (the platform checkout),
`FP_PLATFORM_COMMIT` and `FP_COMPAT_MODE` (`pinned` or `latest`). It runs its tools in pinned containers and
exits non-zero on failure.
