# Follow-up PRD — Google Calendar and Outlook Calendar migration

This follow-up is outside native Calendar increments 1–4. Its scope is migration from Google Calendar and Microsoft Outlook Calendar into native Calendar. Calendar's standard ICS imports remain part of increment 4.

An authorized migration preview must identify supported calendars, records that can be imported and fields requiring user review. Qualification must demonstrate all-day and timezone preservation, recurrence and exception fidelity, duplicate handling, restart-safe retries, and isolation between organizations. Verify with representative exports from each provider. Any direct provider access requires a separately approved credential and egress design.

## Offline ICS migration

| Acceptance | Verification |
| --- | --- |
| Preview one exported calendar only after the existing destination authorization check. Identify the source, show import candidates and flag unsupported metadata without opening external links. | Chromium import dialog and service preview tests |
| Preserve all-day boundaries and zoned weekly recurrences with exceptions. Reject unsupported week boundaries before writing. | Service tests with synthetic Google Calendar and Outlook exports, including a monthly series across both clock changes |
| Preserve duplicate detection, idempotency and tenant isolation. | Replay each import and preview again with the original and an unauthorized organization |

The hosted service, Chromium and signed installation checks for [Calendar #18](https://github.com/fuzzypeanut/calendar/pull/18) passed on AMD64 and ARM64 using synthetic fixtures. Synthetic tests cover moved exceptions. [Calendar #20](https://github.com/fuzzypeanut/calendar/pull/20) adds an export and reimport test for a series ending in a spring-forward gap. The missing occurrence stays skipped.

A separate local AMD64 run used a disposable client and four public exports. The client and public files are outside the repository and CI. The 38 all-day events kept their exclusive ends. A Berlin series kept both exclusions. Two Outlook series kept all 25 monthly occurrences. Replaying the imports after a restart left all 41 records at revision one.

The [file import limits](../../README.md#calendar-interchange) still apply. Complex historical definitions and open-ended series with embedded Windows rules remain unsupported. No direct provider access was added.
