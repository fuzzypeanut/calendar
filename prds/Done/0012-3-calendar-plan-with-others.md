# PRD 0012-3 — Calendar increment 3: plan with others

Status: **Done.** Increment 3 of the [Calendar PRD](0012-calendar-proposal.md), which holds the shared context. Integrated at `a21b6d5` for private controlled development, with the qualified Mail scheduling provider ([evidence](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/verification-calendar.md#increment-3-collaborative-scheduling-qualification) · [Mail interoperability](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/docs/verification-calendar.md#calendar-and-mail-scheduling-interoperability)).

## Increment 3 owner acceptance

| Workflow | Acceptance evidence |
|---|---|
| Attendees | Persist required and optional recipients. Test manual addresses for a member without Contacts access and authorized suggestions with the installed Contacts contract. Revoking Contacts access clears suggestions and leaves manual entry available. |
| Availability | Show bounded busy intervals and their overlap with working hours. Keep unavailable recipients distinct from free recipients. Verify no title, notes or location appears in scheduling assistance. |
| Reminders | Persist multiple reminders per event, expand the actual occurrence schedule, and verify that private calendars and revoked shares cannot expose reminders. Reloading the browser must preserve reminder settings. |
| Invitations | Verify organizer management, recipient-only RSVP, revisions, cancellation, audit and actual provider status. While delivery is unavailable, explicit status must show that no invitation was sent. |
| Workspace | Verify working hours, current-time scroll and optional indicator in day and week views at desktop and mobile sizes. |
| Qualification | Exercise authenticated Shell and independent storage on isolated Compose and Restricted K3s. Record concurrent workloads and provider present and absent behavior. |

In-app invitations bind an explicitly selected canonical account in the current organization. A typed address is independent of that account selection. Contacts suggestions contain an address and contact identifier, so they do not establish a Calendar account or grant availability access. Scheduling assistance checks the calendars the account is authorized to see. Local reminders appear while the Calendar workspace is open.

Email delivery remains gated on the agreed Mail integration. The provider contract must establish current organization and organizer authorization, an idempotent handoff for each invitation version and recipient, update and cancellation delivery, and authoritative acceptance or failure status. Calendar reports email delivery unavailable until a qualified provider and contract exist. It does not dispatch transport requests or treat a saved in-app invitation as an email delivery receipt.

### Mail interoperability acceptance

| Boundary | Acceptance |
|---|---|
| Signed binding | Pin the exact Mail scheduling 1.0.0 contract. With the provider absent or its entitlement withdrawn, retain Calendar and show unavailable status. |
| Organizer delivery | Select a current Mail sender and submit one durable operation per recipient and event revision. Verify real mailbox receipt, update and cancellation, blind recipients, replay, restart and explicit failed or ambiguous resubmission. |
| RSVP ingestion | Match the event UID, organizer, recipient, recurrence identifier, sequence and timestamp to Calendar's dispatch record. Apply only participation status, label email replies unverified, and commit the cursor with the response. Exercise stale, duplicate and cross-organization claims. |
| Joint qualification | Run real Calendar, Contacts and the committed Mail provider in the same disposable organization on Compose and Restricted K3s. Verify native sessions and a real synthetic mailbox. |

The recipient lookup and Mail scheduling bindings use the browser's current Shell session and each provider's current route authorization. Calendar packages the byte-identical Mail OpenAPI artifact from `0454686`. The controlled Mail provider is `54b93db`, with provider qualification evidence at `813e47e`.

An organizer prepares one immutable Mail request per recipient and revision before sending. Calendar uses a stable event UID, blind per-recipient operations, and an organizer binding that stays fixed for the event. Mail remains authoritative for submission state and retries. The browser relays reply pages, whose contents remain unverified claims. Calendar stores response provenance separately and commits an accepted page and its cursor in one transaction. Email reply import cannot update event data or access.
