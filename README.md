# Native Calendar

[The pre-1.0 architecture pause](https://github.com/fuzzypeanut/fuzzypeanut/issues/246) limits new builds
and release checks to Linux AMD64. The release workflow sets `FP_RELEASE_ARCHITECTURES=amd64`.
The default release tools still require both architectures. After stable 1.0, restore the ARM64
runner and required checks, remove the override, and qualify both architectures before advertising ARM64.
Single-architecture staging accepts only development and CI versions. Stable releases still require both archives.

Calendar is a Svelte workspace mounted through the versioned Shell contribution API. The separately built Rust service owns personal events in its PostgreSQL database.

This repository owns Calendar for [FuzzyPeanut](https://github.com/fuzzypeanut/fuzzypeanut). Submit Calendar code, tests and application PRDs here only. The platform installer builds Calendar at the revision in its [suite manifest](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/compat/suite.json). For local integration, set `FP_COMPONENT_DIR_CALENDAR` to the absolute path of this checkout when running the platform installer. The installer still signs the package and submits it to the Registry.

The first development slice includes day, week, month and agenda views, a mini-calendar, keyboard-editable event forms, quick creation, and pointer scheduling. The browser displays timed events in the browser's timezone. The editor retains each timed event's IANA zone and the selected occurrence of ambiguous fall-back times. Spring-forward gaps are rejected. All-day events use an exclusive end date.

## Working hours and the current-time indicator

Open **Calendar settings → Working hours** to set local start and end times. **Use inherited hours** removes your schedule while keeping your time indicator choice. A server or organization lock temporarily takes precedence over a saved schedule. The dialog shows where managed hours come from and keeps the indicator editable. Meeting suggestions refresh the schedule before opening. With no selected hours, Calendar uses 09:00–17:00.

The [settings v1 endpoints](calendar.openapi.yaml) use the signed personal route. Management and diagnosis additionally require the administrative Gateway and a separate permission check. The server layer is a singleton in Calendar's database. The organization and member identifiers come from the delegation. A diagnostic request names an existing member of that organization and returns only sourced scheduling settings. Calendar records the administrator, organization, member and time without recording diagnostic values.

Send working hours as an override, for example `{"value":"08:30-16:30","locked":false}`. The start must precede the end within the same day. Only the server and organization can lock hours. The indicator takes a personal boolean. Send `null` to clear a choice or omit the key to leave it unchanged. An exact retry of the same settings request returns the original revision and snapshot. Legacy preferences use the same data and advance the personal revision.

## Develop and test

You need Docker (with Compose), bash, git and tar. Everything else runs in pinned containers.

```bash
docker build -t fp-calendar:dev .                                           # backend: static musl binary in a scratch image
docker build --target artifact -f Web.Dockerfile -t fp-calendar-web:dev .   # frontend: /dist/main.js in a scratch image
bash tests/compat.sh                 # unit, storage, manifest, service and browser suites against the pinned platform
bash tests/compat.sh pinned service  # or one suite: service (unit, storage, manifest, service) or browser
bash tests/compat.sh latest          # the same against the latest platform
bash tools/licenses.sh               # license policy; regenerates THIRD_PARTY_LICENSES.md
```

The Rust SDK (`Cargo.toml`) and the design system (`Web.Dockerfile`) come from the platform repository at the exact commit pinned in [compat/suite.json](compat/suite.json), until they are published at the beta (PRD 0052 D-3). `tests/compat.sh` fails if the three pins differ. CI builds both images on AMD64 with an image-contents check, runs the license policy, DCO and public-history checks, and runs the service and browser suites against the pinned platform on Linux AMD64 on every pull request, and against the latest platform weekly. Every compatibility bug becomes a regression test under `tests/compat/` here and in each other repository involved.

The browser target exercises the actual mount module with a test-only request fixture. The storage test initializes a network-disabled PostgreSQL database on tmpfs. It checks the actual migration, scoped range overlap and exclusive all-day end dates. Both are component checks. See the [signed Compose and Restricted K3s evidence](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/verification-calendar.md) for the live Shell verification and measured API workload.

Calendar requires Contacts. The manifest check reads the lookup contract from the pinned Contacts repository using Git and jq. The service and browser suites use fixtures for Contacts and Mail. For integration with real Contacts and Mail, run this repository’s [Calendar](tests/signed-browser.mjs) and [Mail scheduling](tests/mail-signed.mjs) workflows against a signed suite installation.

## Releasing

A release is a signed package plus a signed **source**: a static tree (`index.json` and `blobs/sha256/`) that installations add to install and upgrade Calendar from (platform contract [sources v1](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/contracts/sources/v1.md)), in the formats of PRD 0040 and the plugin template. All steps are in `tools/release.sh`, which `.github/workflows/release.yml` runs:

- **Every pull request and `main` (dry run).** The backend image is built for AMD64 natively (static musl binary, scratch runtime) as OCI archives with SBOM and provenance, and scanned by Trivy: any HIGH or CRITICAL finding fails, except owner-approved entries in `tools/trivy-exceptions.txt`, each with an `exp:` date that the release checks; the log lists suppressed findings. The binary is built with `cargo auditable`, so it embeds its dependency list for scanning, and the release fails if Trivy finds no Rust packages in it. The native image and attestations form an OCI index with license-notice and Trivy referrers, pushed to a throwaway local registry, and the package (manifest, `main.js` from `Web.Dockerfile`, the API, Mail scheduling and Contacts lookup contracts) is signed with test-only keys made in the job, verified, and listed in a signed source index. A second release carries the first forward. The `install` jobs then install the result on the platform pinned in `compat/suite.json` with its own Compose installer, on AMD64 (`tests/install.sh`). That platform installs its own build of Calendar, so the test uninstalls it with its data retained in the Administrative Shell, adds this source, trusts the test publisher key and installs the dry-run release. It then checks that the retained calendar is served through the Gateway and that the signed module mounts. Nothing is published and no secret is used.

**This repository publishes nothing.** The platform repository builds Calendar from the commit pinned in its [compat/suite.json](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/compat/suite.json), signs it and publishes it with the rest of the suite (platform [PRD 0095](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/Todo/0095-stable-releases.md#one-release-path), R-1). A tag here starts no release, and this repository needs no release keys, secrets or Pages site.

The Contacts lookup contract in the package is the public file from the Contacts revision in `compat/suite.json`. Both packaging and manifest checks run `bash tools/contacts-contract.sh`. `tools/package.py` fills and signs `manifest.template.json`; the root `package.py` builds the same unsigned manifest for the platform's own installer.

## Integration

In **Rooms and equipment**, Calendar members can see published resources, check busy
times and book a single slot or a daily or weekly series. To delegate management,
approve the optional `org.fuzzypeanut.calendar.administer` permission when installing
Calendar. Select a group of resource managers separately from the group that can open
Calendar. Leave the management group empty to grant access later in Application access.
New resources start closed. Closing a resource hides it from discovery and preserves
existing reservations, which members can still cancel.

The [API](calendar.openapi.yaml) is called through the Shell-owned gateway route. The backend requires mutual TLS, validates the exact delegation through Authorization, then scopes database access by organization and actor. PostgreSQL verifies the server certificate. Run the `migrate` subcommand with the controller-provided migration credential at `FP_DATABASE_URL_FILE`. The runtime uses the controller's separate database credential and workload files under `/run/fp/workload`. Bind `application.json` to the installed `organization` and configure `audit.origin`, `audit.issuer` and `audit.key` with the operator-approved write-only Audit workload credential. Supply the key as base64url-encoded Ed25519 PKCS#8 in the protected runtime configuration. Keep the Audit issuer stable for retries across workload restarts and rotations. Audit verifies the signing key through its own admission authority. Grant only the private Audit destination in the applicable deployment policy.

The [manifest template](manifest.template.json) is input to package staging. It declares Contacts as a required dependency, so the Registry installs Calendar only where Contacts is active, and provides `org.fuzzypeanut.calendar.caldav` through the personal route ([DAV capability 1.0](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/contracts/capabilities/dav-v1.md)). `tests/manifest.sh` checks both. Run `package.py IMAGE MAIN_JS BLOBS KEY_ID --contacts-contract CONTACT_SUGGESTIONS_CONTRACT` (the output of `bash tools/contacts-contract.sh`) in the build container to stage the frontend and API artifacts and emit the exact canonical unsigned manifest to stdout. The OCI manifest or index must already be staged. The authorized publisher signs those bytes and adds the detached signature to the manifest. The template uses the development publisher namespace and must be paired with authorized Calendar-specific trust. Use the same package contract on Compose and Helm. Each target requires independent verification.

Mutation request IDs and revision checks execute in the same transaction as the event write. Calendar records actor, organization, event identifier, operation and revision in its app-owned change journal. The same transaction queues a stable audit event ID. A delivery worker sends metadata-only records to the platform Audit endpoint, retries after outages and marks successful delivery after the ledger acknowledges the event. Event titles, descriptions and locations stay in Calendar storage. The range API rejects dense requests instead of returning a partial schedule.

The private owner-dev installation and production release remain separate gates. Multi-calendar, recurrence, collaboration and interchange are tracked in the [approved PRD](prds/Done/0012-calendar-proposal.md).

## Increment 2 development

Additional calendars use stable IDs and retain the implicit personal calendar for existing events. The range API applies calendar sharing and event visibility before text search. The availability API returns only busy spans. Limited access includes the title and schedule. Availability-only access includes the schedule without event details. An event privacy override can narrow a calendar grant. Custom recipients use canonical account IDs with existing individual calendar grants.

The recurrence selector uses a structured subset of RFC 5545. The server bounds its expansion by the requested date range, candidate size and work budget. Series are anchored to the local calendar date and event timezone. Spring-forward gaps are skipped without counting as occurrences. Fold choices recorded on the event apply to matching ambiguous local times. The recurrence date remains the occurrence key when the event is moved. Following edits keep earlier instances and split the series. These rules prepare for iCalendar interchange in Increment 4. [Recurrence library](https://docs.rs/rrule/0.14.0)

Organization group sharing is pending a least-privilege membership contract. Calendar currently grants access to individual accounts and rechecks platform authorization before applying each grant. Increment 2 remains in isolated development.

## Calendar interchange

Use **Import calendar** to inspect an ICS file, choose a writable calendar you
own, and resolve duplicate UIDs. Replacements require the revision shown in
the review. A stale replacement cancels the batch. Imports are bounded to
240 KiB and 500 event components. A file that has more than one line or
parameter for every 12 bytes, or more than 100 parameters on one line, is
refused before it is read. The compact sample file in the tests has one for
every 16 bytes. This also applies to CalDAV and to subscriptions. The supported subset uses date-valued
all-day events, UTC or recognized IANA timezone identifiers, and Calendar's
native recurrence rules. The parser rejects recurrence constructs it cannot
represent. Calendar preserves usable IANA timezone definitions supplied by the
file and uses its bundled IANA data to interpret local times.

For Google Calendar or Outlook, choose one UTF-8 ICS export at a time. Extract
any archive locally first. After authorization, the preview identifies the
source reported by the file and flags fields such as reminders and attachments
for review. It does not contact the provider or fetch linked content. An explicit
week start is accepted when it preserves the native recurrence. Calendar rejects
non-Monday week starts on multi-week rules with explicit weekdays. Outlook
monthly patterns such as “third Wednesday” are supported when the file
specifies one weekday and one positive position matching the first event.
A timed series includes only starts through its exact cutoff instant.

File imports also accept exact Windows timezone names such as `Eastern Standard
Time`. Calendar uses the Unicode CLDR default IANA zone for each name and its
bundled daylight-saving rules. Check dates for regional differences. For
Outlook files with an embedded Windows timezone, Calendar checks a fixed
offset or a pair of annual changes against the mapped zone for each year
of the event or finite series. For conflicting or more complex rules, or
an open-ended series with an embedded Windows zone, export using IANA names
or UTC. CalDAV and subscriptions still require IANA names or UTC.

**Export calendar** downloads one personal or named calendar. Named exports
require full access and apply the current event visibility rules to every
series and exception. Shared exports omit attendee and reminder details.
One file is bounded to 2 MiB, 2,000 events and 4,000 exceptions. The page
downloads a larger calendar as several complete files. A single event that
is larger than one file cannot be exported.

## Limits on expensive answers

Calendar builds event lists, exports, CalDAV answers and imports within a
fixed share of its memory. An answer may use 4 MiB. Only a few expensive
answers are built at the same time, and one member cannot occupy all of
these places. A request that finds no place within 5 seconds is refused with
`503`, `CALENDAR_BUSY` and `Retry-After`.

No event is left out silently. A list of events that is too large is refused
with `ANSWER_TOO_LARGE`. The page then asks for fewer days at a time and
names a day it cannot show. A CalDAV report names each event that did not fit
with the status `507`, so the device can ask for it again.

The calendars that others share with a member have less room in the general
view, usually 512 KiB together. One that does not fit is left out and named, and
appears again in a shorter date range. Two limits remain: an event that is
larger than 4 MiB with all its changed occurrences cannot be changed or deleted
over CalDAV, only on the page (a device can also send at most 64 KiB for one
event with its changed occurrences), and an answer of 4 MiB must be received within 60
seconds, which needs about 560 kbit/s.

## Limits on what is stored

| | One calendar | One member |
| --- | --- | --- |
| Events | 10,000 | 20,000 |
| Changed or cancelled occurrences | 20,000 | 40,000 |
| Upcoming reservations | | 500 |

These limits are fixed and apply to every organization. They bound what one
member can add to the database. At 10 new events on each of 250 working days, a
calendar is full after four years.

| A member | sees |
| --- | --- |
| adds an event at the limit | "There is no room for more events. A calendar holds 10,000 and a member 20,000. Delete events that are no longer needed." |
| changes one occurrence of a series at the limit | "There is no room for more changed occurrences. A calendar holds 20,000 and a member 40,000. Delete series that are no longer needed." |
| makes a 501st upcoming reservation | "You have 500 upcoming reservations. Cancel one that you no longer need." |
| imports a file that does not fit | the first or second message, and nothing of the file is stored |
| adds an event with a phone or another CalDAV device | the device's own message; Calendar answers with the status `507` |

An editor who adds events to somebody else's full calendar sees the same
messages; the owner makes room by deleting events.

Events count for the owner of the calendar, whoever adds them. A write that
goes beyond a limit is refused as a whole with `EVENT_LIMIT`,
`EXCEPTION_LIMIT` or `BOOKING_LIMIT` (over CalDAV with the status `507`). An
import counts what it would really store. Data that is already above a limit
stays readable, and it can be changed and deleted. Only cancelling occurrences
has twice the room of the second row, so a member at that limit can still
cancel one, or delete the series. Subscribed calendars do not count: a member
has at most 100 calendars, and one feed is limited to 240 KiB.

One list or CalDAV answer still holds at most 2,000 events and 4,000 changed
occurrences. A larger calendar is read by date range, and exported in parts.

Two kinds of small rows have no limit yet: the journal of changes, about 640
bytes for each change, and reservations with their cancellations, about 360
bytes each. A member who makes 10 changes on each of 250 working days and 100
reservations adds about 1.6 MB in a year. See [the item for after
1.0](prds/README.md#noted-for-after-10).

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

A subscription is refreshed without a request of its owner. Calendar therefore
asks Authorization with its own workload key whether the owner may still use
Calendar ([PRD 0098](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/Todo/0098-background-access.md)):
before a download, while it runs and directly before the result is stored.
Refreshes end within 5 seconds of a withdrawal, a disabled account included,
with any number of replicas. The subscription and its events stay, the owner
sees that refreshing is paused, and it resumes about a minute after access
returns. Without an answer from Authorization nothing is refreshed either.
`GET /health` reports `background.pausedMembers`, `deniedSince`,
`unansweredChecks` and `lastCheckStatus`, and Calendar logs the same, without
naming anyone.

## CalDAV development surface

The selected-calendar credentials use the existing connected-device
lifecycle and `caldav` protocol purpose. The public development collection is
`/dav/caldav/`, with discovery at `/.well-known/caldav`. Calendar supports
discovery, calendar queries and multiget. Devices can create, update and delete
events on selected calendars the account owns, and on shared calendars where
it is an editor or manager. Other shared calendars and subscribed calendars are
read-only over CalDAV. Creation uses `If-None-Match: *`. Updates and deletes
require the current strong ETag in `If-Match`. Fetch the current representation
after a write before issuing a subsequent edit.

Credential issuance requires native reauthentication and current full-detail
access to each selected collection. Revoke individual devices from Calendar’s
Connected devices panel. Enable the development surface through the existing
Shell deployment configuration.
