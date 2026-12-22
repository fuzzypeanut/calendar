# PRD 0012-4 — Calendar increment 4: interoperate

Status: **Done.** Increment 4 of the [Calendar PRD](0012-calendar-proposal.md), which holds the shared context. Calendar `1.0.0-dev.10` is integrated at `ae077f7`, and the shared-calendar CalDAV writes slice passed the CI service suite ([evidence](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/verification-calendar.md#increment-4-interoperability-candidate)). Under the 2026-12-13 definition of done the open items below are not implementation work: Apple Calendar, DAVx5 and the CalDAV client scenarios, signing dev.14 and its owner-dev rollout are on the [owner checklist](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/owner-checklist.md); signed Compose and Restricted K3s qualification of shared writes and production release are in [PRD 0061](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/Todo/0061-foundation-release-qualification.md); durable reminders wait for a shared notification capability that does not exist yet.

## Increment 4 owner acceptance

Use the approved `bad90df` baseline. Keep Google and Microsoft migration and
enterprise resource booking in their separate PRDs.

| Requirement | Acceptance evidence |
|---|---|
| ICS interchange | Preview without writes. Commit explicit duplicate choices and reject stale conflicts. Round-trip stable UIDs, individual exceptions, dates with exclusive ends, timezone definitions and attendee roles on a mixed fixture. Reject malformed and oversized input. Compare exports across sharing and privacy levels. |
| Subscriptions | Accept only operator-approved HTTPS destinations. Verify bounded downloads, redirect denial to unapproved targets, configurable refresh, last good snapshot on failure, and client-side and server-side read-only behavior. |
| CalDAV | Verify discovery, collection scoping, bounded reports, ETags, synchronization, conditional writes, private detail redaction and next-request credential revocation on signed Compose and Restricted K3s. Record protocol coverage separately from each actual client and platform tested. |
| Preferences | Save working hours and time-indicator settings in one authenticated browser and verify them in a second browser under the same account. Verify independent account and organization settings, invalid ranges and migration of existing Calendar data. |
| Received invitations | Use a real authorized Mail inbox and verify explicit import, UID-based duplicate handling and Calendar RSVP via the qualified transport. Verify other attendees and organizers cannot be impersonated, and Mail absence leaves manual scheduling available. |
| Reminders | Keep local reminders available. Verify durable background delivery only against an existing qualified shared capability and record any missing dependency. |
| Regressions | Repeat signed Mail and Contacts workflows, audit and tenant withdrawal checks, and bounded populated recurrence workload measurements. |

### Open Calendar qualification and follow-ups

Calendar `1.0.0-dev.10` is integrated for private controlled development.
Further Calendar feature development is frozen following integration.

| Open item | Scope |
|---|---|
| Apple Calendar and DAVx5 | Verify each actual client in its native environment, including discovery, bidirectional sync, recurrence and credential withdrawal. |
| CalDAV protocol qualification | Complete the mandatory interoperability scenarios and record coverage by operation and client. The current Thunderbird result covers one actual client and a defined set of operations. |
| Shared-calendar CalDAV writes | Implemented for Calendar `1.0.0-dev.14` and verified by the service suite on CI (see [the slice](#shared-calendar-caldav-writes-slice)). Signing the release, owner-dev rollout, and signed Compose and Restricted K3s qualification remain open. |
| Durable reminders | Use a future qualified shared notification capability. Calendar currently supports local reminders while its workspace is open. |
| Google and Microsoft migration | [Separate provider migration PRD](../Todo/0056-calendar-provider-migration.md). |
| Enterprise resource booking | [Separate resource booking PRD](../Todo/0057-calendar-resource-booking.md). |
| Production release | Complete production, recovery, accessibility, security and interoperability qualification before release. |

### Shared-calendar CalDAV writes slice

The owner approved this slice during the feature freeze. It ships as a new
signed Calendar development release. CalDAV writes follow the browser rules
for shared calendars.

| # | Acceptance criterion | Implementation | Verification (`run-service.sh` fixture) |
|---|---|---|---|
| 1 | An Editor and a Manager can each create with `If-None-Match: *` and get 201. The event is stored under the calendar owner in the shared calendar, and the owner sees it in range reads. | `dav.rs` `write`; owner parameter of `store_event` and `matching` | `caldav-shared` |
| 2 | With the ETag the editor read, update returns 204 and delete returns 204. A stale ETag returns 412. | `dav.rs` `write` ETag under the editor's projection | `caldav-shared` |
| 3 | Availability, Limited, Full, ungranted and cross-organization actors get 403 or 404 on PUT and DELETE, and the stored event is unchanged. | `dav.rs` `write` requires Editor | `caldav-shared` |
| 4 | Revoking a direct grant or withdrawing group membership denies the next write. | Access re-read with the calendar row lock on every write | `caldav-shared`, `caldav-group-write`, `caldav-group-withdrawn` |
| 5 | A non-owner gets 412 and no change when the event or any exception has attendees or reminders, when the body adds attendees, or when the event or an exception is private to them. | `dav.rs` non-owner guards | `caldav-shared` |
| 6 | A non-owner cannot create an event with non-default visibility. A non-owner update keeps the stored visibility. | `dav.rs` non-owner guards | `caldav-shared` |
| 7 | Each editor create, update and delete records the editor as actor, and platform Audit receives the editor as `actorId`. | `calendar_event_changes.owner_id` stays the actor | Audit SQL check in `run-service.sh` |
| 8 | Two concurrent PUTs with the same ETag, by the owner and an editor, give exactly one 204 and one 412. | Calendar row lock and owner-keyed advisory lock | `caldav-shared` |
| 9 | `current-user-privilege-set` includes `write` for Owner, Manager and Editor only, and never for subscription calendars. | `dav.rs` `writable` | `caldav-shared`, `subscriptions` |
| 10 | Owner CalDAV, browser sharing, group sharing and iCalendar import still pass. | Owner path unchanged; import passes the actor as owner | `caldav`, `increment-two`, `group-sharing`, `interchange` |
| 11 | The Calendar manifest version is bumped and STATUS.md records the release and CI evidence. | `manifest.template.json`, STATUS.md | Manifest diff, CI run |

Verification: `bash tools/distribution/qualify-ci.sh service calendar` passed on
GitHub CI ([run](https://github.com/fuzzypeanut/fuzzypeanut/actions/runs/48507516997/job/149017066166)), including the interchange, subscription and CalDAV
modes. Release gates still open: signing `1.0.0-dev.14`, owner-dev rollout,
signed Compose and Restricted K3s qualification of shared CalDAV writes, and
actual-client coverage (Apple Calendar, DAVx5).
