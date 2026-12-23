# Follow-up PRD — Google Calendar and Outlook Calendar migration

This follow-up is outside native Calendar increments 1–4. Its scope is migration from Google Calendar and Microsoft Outlook Calendar into native Calendar. Calendar's standard ICS imports remain part of increment 4.

An authorized migration preview must identify supported calendars, records that can be imported and fields requiring user review. Qualification must demonstrate all-day and timezone preservation, recurrence and exception fidelity, duplicate handling, restart-safe retries, and isolation between organizations. Verify with representative exports from each provider. Any direct provider access requires a separately approved credential and egress design.

## Offline ICS increment

| Acceptance | Verification |
| --- | --- |
| Preview one exported calendar only after the existing destination authorization check. Identify the source, show import candidates and flag unsupported metadata without opening external links. | Chromium import dialog and service preview tests |
| Preserve all-day boundaries and zoned weekly recurrences with exceptions. Reject unsupported week boundaries before writing. | Google Calendar and Outlook synthetic exports in the service suite |
| Preserve duplicate detection, idempotency and tenant isolation. | Replay each import and preview again with the original and an unauthorized organization |

Qualification against representative real exports and replay across a service restart remain open. There is no direct provider connection.
