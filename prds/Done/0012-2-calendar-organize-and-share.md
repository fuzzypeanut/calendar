# PRD 0012-2 — Calendar increment 2: organize and share

Status: **Done.** Increment 2 of the [Calendar PRD](0012-calendar-proposal.md), which holds the shared context. Signed Increment 2 qualified on isolated Compose and Restricted K3s, and the owner approved controlled integration; signed `1.0.0-dev.3` went to owner-dev ([evidence](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/verification-calendar.md#increment-2-controlled-development-qualification)).

## Increment 2 owner review

Increment 1 is accepted as the development foundation. Qualify Increment 2 in disposable environments before coordinated owner-dev integration. Production release remains blocked.

| Owner requirement | Increment 2 acceptance evidence |
|---|---|
| Repeat selector | Chromium selects no repeat, daily, every other day, weekly, every two weeks, monthly by date, monthly by ordinal weekday, annually, weekdays and a custom interval with selected weekdays. Verify the exact dates for end-by-date, count and never. |
| Edits and deletes | For each operation verify single, following and entire-series scope, stable recurrence identifiers, retained earlier events, unchanged siblings, stale revisions, replay and restart. Verify spring gaps, autumn folds, month-end, leap-day and iCalendar rule round trips. |
| Calendar organization | Create two named calendars with distinct colors, toggle each independently, and verify authorized search and independent free, busy and tentative state. Verify upgrade from a populated Increment 1 database. |
| Sharing and privacy | With distinct recipients and group membership, verify availability-only, limited, full, editor and manager grants. Verify default, private and explicitly shared event visibility for each level. Show the same event as Busy and by title to differently authorized recipients. Assert hidden fields are absent from range, search and availability payloads. Reuse that authorization boundary for notifications, exports and connected-device access as those operations land. Verify current membership, grant withdrawal, mutation permissions and cross-tenant denial. |
| Workspace corrections | Verify searchable human-readable timezone choices, unwrapped timezone display at 320 px, fold controls only for ambiguous local times, and consistent Save/Cancel placement from both creation modes. |

The integrated Authorization group administration endpoint requires `platform.groups.create`. Calendar needs a separately approved read-only contract that can check a current actor's membership in explicitly named groups in the delegated organization. Keep that platform change separately reviewable and test grant withdrawal without extending route or group administration privileges.

The owner approved a separate read-only Authorization contract for group sharing. Verify the exact application route and organization binding, operator-approved stable group IDs, current subject only, nonmembership, cross-organization denial, missing application admission and withdrawal on the next check. Ship platform changes separately from Calendar group grants.
