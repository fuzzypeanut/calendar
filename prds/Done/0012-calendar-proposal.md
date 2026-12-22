# Approved PRD — Native Calendar

Status: **Done** (definition of done, 2026-12-13). This PRD holds the shared Calendar context and Increment 1, which the owner accepted at `aad7d07` ([verification](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/verification-calendar.md)). The later increments are done: [0012-2 organize and share](0012-2-calendar-organize-and-share.md), [0012-3 plan with others](0012-3-calendar-plan-with-others.md) and [0012-4 interoperate](0012-4-calendar-interoperate.md). Manual gates are on the [owner checklist](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/owner-checklist.md); production gates are in [PRD 0061](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/Todo/0061-foundation-release-qualification.md).

The owner approved all four increments on 2026-12-07. Implement and verify them in the Calendar worktree. Use the existing signed Shell, deployment controller and authorization boundaries. Persistent owner-dev integration requires coordinated authorization. Production release remains blocked. [Calendar specification](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/SPECIFICATION.md#114-calendar)

## Product outcome and scope

People can organize appointments, see what is coming, coordinate with others and take their data to another calendar client. The first release provides a usable personal schedule in the existing workspace. Deliver subsequent increments independently and prepare each verified increment for the signed package workflow. Use mature calendar applications as functional and usability benchmarks with an original native interface. Calendar requires Contacts (owner decision 2026-12-12; see the amendment below). It must be independently useful without Mail or AI.

Scope covers day, week, month and agenda views, multiple calendars, timed and all-day events, timezone-aware recurrence and exceptions, sharing, reminders, attendees and responses, free-busy, iCalendar, standards-based invitations and qualified CalDAV. Use shared Svelte controls and OS locale and time formatting as appropriate. Outlook or Google Calendar account connectors, enterprise resource booking, an SMTP server and new shared infrastructure are outside this PRD.

## Dependencies

Amendment 2026-12-13 (owner decision 2026-12-12, [decision register](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/decisions.md#product-architecture-directive-answers-owner-directed-2026-12-12)): Calendar requires Contacts. It replaces "Calendar must be independently useful without Contacts" and "Permit typed addresses when Contacts is unavailable". Calendar's CalDAV route is now resolved from the `caldav` capability it provides ([DAV capability 1.0](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/contracts/capabilities/dav-v1.md)).

- Use the existing signed application lifecycle, canonical Identity, Authorization, Audit, Shell and design system. Use the PRD 0005 controlled-development baseline integrated at `5783f4c` and recorded at `56f547a`.
- Calendar requires Contacts. Its manifest declares `org.example.contacts` as a required dependency, so the Registry refuses to install Calendar without it (`DEPENDENCY_MISSING`), and the installer activates Contacts first.
- Contacts lookup stays an optional capability for attendee suggestions, because a member may have no access to Contacts. Resolve through the declared capability and current book permissions. Typed addresses always work, with or without suggestions. Use the [integrated recipient lookup contract](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/components/contacts-starter/contact-suggestions.openapi.json).
- Local reminders work independently. Use Mail or Notification delivery only through a qualified existing contract. Surface pending and failed delivery states until a real transport is available.
- Reuse the scoped connected-device credential model for CalDAV, with a distinct protocol purpose and selected-calendar grants. Enable support only after interoperability and destinations are qualified.

## Data and contracts

| Boundary | Design and acceptance |
|---|---|
| Storage | Calendar owns an independent PostgreSQL database, runtime and migration identities, and a versioned schema. Scope calendars and event resources to an organization and canonical owner. Preserve event UID, attendees as historical addresses, and modification history independent of Contacts. Store only Calendar data. |
| Time | Persist timed events with timezone identity and sufficient local intent for recurrence. Store all-day ranges as dates with exclusive end dates. Expand recurrence only within a bounded requested interval and preserve exception IDs. Handle timezone gaps, folds, and series edits explicitly. |
| API | Publish versioned bounded range queries and CRUD for calendars and events, revision preconditions, and idempotent writes. Apply the standard error envelope. Provide separate authorized availability, reminder and invitation operations when their corresponding increment lands. |
| Sharing and privacy | Default to private. Verify organization, actor, and resource permission on every read and mutation. Free-busy gives only the authorized availability detail. Revocation affects next reads and sync. Authorize search and notifications before disclosing metadata. |
| Invitations and reminders | Store organizer, attendees, replies and delivery state. Use a durable operation identifier to prevent duplicate sends across retries. Send through approved delivery only with deliberate user action. Offer local reminders without Mail. Keep invite response permission separate from event edit. |
| Interchange | Use a mature iCalendar parser and bounded imports, explicit preview and conflict handling. Preserve UIDs, timezones, recurrence and exceptions for documented supported formats. Use existing HTTPS routing and separately scoped CalDAV credentials. |

## Delivery sequence and acceptance

| Increment | Independently usable workflow | Verification |
|---|---|---|
| 1. Personal scheduling | Open Calendar from the Shell, navigate day, week, month and agenda using a mini-calendar and Today/previous/next toolbar. Create by click or dragging a time range, edit in a quick popover or comprehensive editor, reschedule by dragging, resize to change duration, and delete. Support keyboard equivalents, timed and all-day events, timezone, title, description and location, a full-width responsive workspace and both themes. | Chromium completes each operation and observes the same state after reload and app restart. Verify revision conflicts, unauthorized actor and organization denial, DST transitions in two zones, keyboard and 320 px layouts, and signed deployment. |
| 2. Organize and share | Add calendars, set colors and visibility, search authorized events, share read or edit access, and set busy/free or tentative status. Support daily, weekly, monthly, yearly and custom recurrence with exceptions and edits to one occurrence, following occurrences or the entire series. | Verify range bounds, timezone/database recurrence vectors, series and occurrence edits, calendar and event access, stale revisions and immediate withdrawal. Ensure keyboard and screen-reader semantics remain available alongside pointer interactions. |
| 3. Plan with others | Add required and optional attendees with authorized Contacts autocomplete or manual entry. Check free/busy and use scheduling assistance, configure local reminders, deliver invitations through qualified transport and track RSVPs and explicit delivery failures. | Test private and shared availability, authorized suggestion and revocation, a member without Contacts access, absent Mail, restart and retry behavior, and actual delivery against qualified test infrastructure. Verify response updates and audit records. |
| 4. Interoperate | Import and export iCalendar with preview and conflict management, subscribe read-only to external ICS at approved destinations, and connect an approved CalDAV client with independently scoped credentials and selected-calendar grants. | Test stable UIDs, round trips of all-day, recurrence, exceptions and zones, malformed and oversized input, conflict review, authenticated sync and revocation, and representative actual clients before advertising support. |

## Qualification and traceability

| Source | Required evidence |
|---|---|
| Specification §11.4 | Native scheduling, collaboration, reminders, sharing, recurrence and interoperability through the increments above. |
| Specification §15 B, F and L | Tenant and resource isolation, real invitation delivery and Contacts suggestion permission, plus safe parser, credential and audit behavior. |
| Specification §15 C, D and K | Independently built, signed package; install and lifecycle and safe upgrade; keyboard, accessible forms, error and empty states, responsive layout and dark/light themes. |
| Specification §§12–13 | Compose and Helm qualification, migration and recovery, app-owned backups, representative event range/recurrence workloads and production release checks. |

Record correctness fixtures for spring and fall DST, calendar-day semantics, recurrence exceptions, cross-tenant access, import conflict, absent optional capabilities and live browser usability. Measure range-query and recurrence performance in a representative populated calendar; disclose the workload and timeout bounds. Maintain production release and accessibility qualification separately from private owner-dev increments. [Product interoperability acceptance](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/SPECIFICATION.md#15-mandatory-platform-acceptance-scenarios) · [Foundation release gates](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/Todo/0061-foundation-release-qualification.md)

## Owner amendments and qualification conditions

Use Svelte, strict TypeScript and the shared design system, a Rust backend and an application-owned PostgreSQL database. Lower-level rendering and recurrence libraries require suitable licenses. Use Docker for development and verification and qualify Compose and Helm as peers. Use unique isolated project, network, container and volume names. Keep any shared contract changes independently reviewable. Track [Google Calendar and Outlook migration](../Todo/0056-calendar-provider-migration.md) and [enterprise resource booking](../Todo/0057-calendar-resource-booking.md) separately.

| Owner requirement | Acceptance evidence |
|---|---|
| Personal workspace | In Chromium, switch through all four views and date navigation, create via click and drag, move and resize via pointer and keyboard, edit all fields, delete, reload and restart. Exercise at 320 px and desktop in both themes. Verify every visible action. |
| Recurrence and sharing | Verify each supported frequency, single/following/series edits, repeated-hour and missing-hour vectors in two zones, exclusive all-day dates, private defaults, stale revision rejection and next-request grant withdrawal. |
| Collaborative scheduling | Exercise manual attendees with optional providers absent, both attendee roles, privacy-filtered availability, restart-safe reminders, real delivery and rejection, response permission, retry deduplication and audit. |
| Interoperability | Verify preview/commit conflict handling, ICS fidelity, rejected unapproved subscription destinations, and real CalDAV client sync and revocation. |
| Scalability | Record data size, concurrent clients, duration, latency distribution, CPU and memory, timeout and error counts, range and expansion limits, and correctness during concurrent mutations. Record workload results separately from release qualification. |
