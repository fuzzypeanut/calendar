# Native Calendar

Calendar is a Svelte workspace mounted through the versioned Shell contribution API. The separately built Rust service owns personal events in its PostgreSQL database.

The first development slice includes day, week, month and agenda views, a mini-calendar, keyboard-editable event forms, quick creation, and pointer scheduling. The browser displays timed events in the browser's timezone. The editor retains each timed event's IANA zone and the selected occurrence of ambiguous fall-back times. Spring-forward gaps are rejected. All-day events use an exclusive end date.

## Build and component checks

Run from the repository root with uniquely named local image tags.

```sh
docker build -f components/calendar/Dockerfile -t fp-calendar-api:dec07-local .
docker build --target artifact -f components/calendar/Web.Dockerfile -t fp-calendar-web:dec07-local .
docker build --target browser -f components/calendar/Web.Dockerfile -t fp-calendar-browser:dec07-final .
bash components/calendar/tests/run-storage.sh
```

The browser target exercises the actual mount module with a test-only request fixture. The storage test initializes a network-disabled PostgreSQL database on tmpfs. It checks the actual migration, scoped range overlap and exclusive all-day end dates. Both are component checks. See the [signed Compose and Restricted K3s evidence](../../docs/verification-calendar.md) for the live Shell verification and measured API workload.

## Integration

The [API](calendar.openapi.yaml) is called through the Shell-owned gateway route. The backend requires mutual TLS, validates the exact delegation through Authorization, then scopes database access by organization and actor. PostgreSQL verifies the server certificate. Run the `migrate` subcommand with the controller-provided migration credential at `FP_DATABASE_URL_FILE`. The runtime uses the controller's separate database credential and workload files under `/run/fp/workload`. Bind `application.json` to the installed `organization` and configure `audit.origin`, `audit.issuer` and `audit.key` with the operator-approved write-only Audit workload credential. Supply the key as base64url-encoded Ed25519 PKCS#8 in the protected runtime configuration. Keep the Audit issuer stable for retries across workload restarts and rotations. Audit verifies the signing key through its own admission authority. Grant only the private Audit destination in the applicable deployment policy.

The [manifest template](manifest.template.json) is input to package staging. It declares Contacts as a required dependency, so the Registry installs Calendar only where Contacts is active, and provides `org.fuzzypeanut.calendar.caldav` through the personal route ([DAV capability 1.0](../../contracts/capabilities/dav-v1.md)). `tests/manifest.sh` checks both. Run `package.py IMAGE MAIN_JS BLOBS KEY_ID` in the build container to stage the frontend and API artifacts and emit the exact canonical unsigned manifest to stdout. The OCI manifest or index must already be staged. The authorized publisher signs those bytes and adds the detached signature to the manifest. The template uses the development publisher namespace and must be paired with authorized Calendar-specific trust. Use the same package contract on Compose and Helm. Each target requires independent verification.

Mutation request IDs and revision checks execute in the same transaction as the event write. Calendar records actor, organization, event identifier, operation and revision in its app-owned change journal. The same transaction queues a stable audit event ID. A delivery worker sends metadata-only records to the platform Audit endpoint, retries after outages and marks successful delivery after the ledger acknowledges the event. Event titles, descriptions and locations stay in Calendar storage. The range API rejects dense requests instead of returning a partial schedule.

The private owner-dev installation and production release remain separate gates. Multi-calendar, recurrence, collaboration and interchange are tracked in the [approved PRD](../../prds/Done/0012-calendar-proposal.md).

## Increment 2 development

Additional calendars use stable IDs and retain the implicit personal calendar for existing events. The range API applies calendar sharing and event visibility before text search. The availability API returns only busy spans. Limited access includes the title and schedule. Availability-only access includes the schedule without event details. An event privacy override can narrow a calendar grant. Custom recipients use canonical account IDs with existing individual calendar grants.

The recurrence selector uses a structured subset of RFC 5545. The server bounds its expansion by the requested date range, candidate size and work budget. Series are anchored to the local calendar date and event timezone. Spring-forward gaps are skipped without counting as occurrences. Fold choices recorded on the event apply to matching ambiguous local times. The recurrence date remains the occurrence key when the event is moved. Following edits keep earlier instances and split the series. These rules prepare for iCalendar interchange in Increment 4. [Recurrence library](https://docs.rs/rrule/0.14.0)

Organization group sharing is pending a least-privilege membership contract. Calendar currently grants access to individual accounts and rechecks platform authorization before applying each grant. Increment 2 remains in isolated development.

## Calendar interchange

Use **Import calendar** to inspect an ICS file, choose a writable calendar you
own, and resolve duplicate UIDs. Replacements require the revision shown in
the review. A stale replacement cancels the batch. Imports are bounded to
240 KiB and 500 event components. The supported subset uses date-valued
all-day events, UTC or recognized IANA timezone identifiers, and Calendar's
native recurrence rules. The parser rejects recurrence constructs it cannot
represent. Calendar preserves usable IANA timezone definitions supplied by the
file and uses its bundled IANA data to interpret local times.

**Export calendar** downloads one personal or named calendar. Named exports
require full access and apply the current event visibility rules to every
series and exception. Shared exports omit attendee and reminder details.
An export is bounded to 2 MiB, 2,000 events and 4,000 exceptions.

## Subscription inputs

Use the existing controller application-input projection with the signed
`calendar-subscriptions` egress profile. At the application scope, supply
`egress.calendar-subscriptions.json` for the controller to mount at
`/run/fp/application/egress/calendar-subscriptions.json`. Use
`{"destinations":[]}` to leave external scheduling unavailable. An approval
contains an HTTPS origin, a pinned operator-approved IP address and an
optional PEM trust root in `ca`.

```json
{"destinations":[{"origin":"https://calendar.example.test:8443","address":"192.0.2.10"}]}
```

The worker uses the approved address with normal hostname and certificate
verification. It does not follow redirects or honor proxy environment
variables. Refresh replaces the snapshot atomically and preserves the last
good snapshot on failure. The subscribed calendar is read-only and private
to its owning account.

## CalDAV development surface

The selected-calendar credentials use the existing connected-device
lifecycle and `caldav` protocol purpose. The public development collection is
`/dav/caldav/`, with discovery at `/.well-known/caldav`. Calendar supports
discovery, calendar queries and multiget. Devices can create, update and delete
events on selected calendars the account owns. Shared and subscribed calendars
are read-only over CalDAV. Creation uses `If-None-Match: *`. Updates and deletes
require the current strong ETag in `If-Match`. Fetch the current representation
after a write before issuing a subsequent edit.

Credential issuance requires native reauthentication and current full-detail
access to each selected collection. Revoke individual devices from Calendar’s
Connected devices panel. Enable the development surface through the existing
Shell deployment configuration.
