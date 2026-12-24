# Follow-up PRD — Enterprise Calendar resource booking

Status: **Done**. [Calendar #14](https://github.com/fuzzypeanut/calendar/pull/14) merged as `c7b0f76`.
The [service and browser tests](https://github.com/fuzzypeanut/calendar/actions/runs/51516019041)
and [signed upgrade and installation checks](https://github.com/fuzzypeanut/calendar/actions/runs/51516018715)
passed on AMD64 and ARM64. Local AMD64 checks also exercised the signed plugin in Compose and Restricted K3s.

[Calendar #15](https://github.com/fuzzypeanut/calendar/pull/15) covers reading availability without waiting on a booking writer.

**Open owner decision.** Should a resource manager be able to limit how much time one member can reserve? Current limits apply per reservation, so one member can fill the entire booking window with separate reservations.

This follow-up is outside native Calendar increments 1–4. Its scope is scheduling organization-managed rooms and equipment through Calendar.

Qualification must demonstrate authorized resource discovery and booking, conflict handling under simultaneous booking attempts, cancellation and revision handling, applicable policies for recurring slots, bounded availability disclosure and organization isolation. Resource policy and identity ownership require an explicit design before implementation.

## Design

Calendar owns a room or equipment item under an organization and a stable UUID. It has no
login, mailbox or personal calendar. Identity supplies the member UUID and organization.
The optional `org.fuzzypeanut.calendar.administer` route grant lets a resource manager
create, edit and close resources. The service checks that exact delegation with Authorization
on every management request, including when a parent route matches. A CalDAV credential
cannot book or administer resources.

Publishing a resource makes its name, kind and booking limits available to interactive
Calendar members of that organization. A manager sets the longest slot, how far in advance
a member can book, and the maximum number of occurrences (one disables repeats).
Closing a resource stops discovery and new reservations. Existing reservations survive
policy changes. Members see and cancel their own reservations even after closure.

A reservation belongs to its booking member and refers to one resource. Calendar shows
it in that member's schedule and counts it as busy in personal scheduling assistance. Import, event sharing, invitations and CalDAV event writes
cannot claim or release it. A daily or weekly series uses local wall time in a named time
zone. Resolve each slot with Calendar's gap and fold rules before accepting the whole
series. Store UTC intervals with an exclusive end. Availability returns only clipped busy
intervals for one open resource over at most 31 days, without booking IDs or member data.

Serialize writes on the organization and resource row. Check current policy, revision and
all overlaps inside that transaction. Commit the slots and one metadata-only audit entry
together. A revision applies to the whole reservation. Members can reschedule a series
until it starts. A failed reschedule leaves every original slot intact. Cancelling a
series releases its unused time and preserves elapsed use. The same actor and request key replay one result for the same input.

## Qualification

| Requirement | Evidence required |
| --- | --- |
| Resource ownership and permissions | Live Authorization allows only the management route to set policy. Reject a personal proof on that route, device access, other organizations and access after revocation. |
| Scheduling | Two members racing for the same time produce one reservation. Adjacent times and independent resources work. A recurring conflict changes no slots. Test time changes, gaps and policy limits. |
| Revisions and cancellation | Stale edits, changed retries and another member's cancellation fail. A valid cancellation frees the slots once. Verify the audit payload and retained data after migration. |
| Disclosure and usability | Inspect the raw availability response, limits and clipping. Exercise booking, conflict feedback, rescheduling and cancellation in the Calendar browser workflow. |
