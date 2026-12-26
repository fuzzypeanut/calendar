# PRD 0070 — Calendar: settings levels

Status: **In progress.** Applies [server, organization and personal settings (0066)](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/Todo/0066-settings-levels.md) to Calendar. The [Calendar PRD](../Done/0012-calendar-proposal.md) holds the shared context.

## Current state

Calendar stores each member's working hours and current-time indicator on the server. It has no server or organization settings, so everyone starts from the same built-in hours.

## Settings

| Setting | Level | Rule |
| --- | --- | --- |
| Working hours | Server, organization, personal | `override` |
| Current-time indicator | Personal | |

## Requirements

| ID | Measurable acceptance criterion | Verification |
| --- | --- | --- |
| K-1 | Calendar declares the settings above and implements settings v1, including diagnosis. | Shared contract fixtures |
| K-2 | A member who never chose working hours follows the organization's or, if it has none, the server's, including later changes. A member who chose their own keeps them unless an administrator locks the setting. | Service: each level set or unset, locked at each level, unlocked again |
| K-3 | Everything that uses working hours uses the effective value. | Service and browser |
| K-4 | Members can return to the inherited hours with one action. | Browser |
| K-5 | Diagnosis shows the effective hours and their level. It shows no events, calendars or availability. | Service, including the raw response |
| K-6 | Existing personal values are unchanged by the upgrade. | Migration test |

Blocked senders are Mail's setting. Mail does not pass on meeting replies from them ([Mail 0067](https://github.com/fuzzypeanut/mail/blob/main/prds/Todo/0067-mail-settings-and-blocked-senders.md)).

## Out of scope

- Working hours for each day of the week, and organization holidays.

## Personal reset increment

| Criterion | Implementation | Regression check |
| --- | --- | --- |
| K-4 | Clear both hours together while retaining the personal indicator and preventing stale browser imports | tests/service.py and tests/browser.mjs |
| K-6 | Relax both hour columns without rewriting existing preferences | tests/storage.sql |

The inherited hours currently use the built-in schedule. Organization and server resolution remain open.

On 2026-12-26, `bash tests/compat.sh pinned service` passed against platform
`7a544f2fa257a064e6289658fcb2cdf419e712e7`, including migration and preference tests.
`docker build -f Web.Dockerfile --target browser .` passed the Chromium reset fixture.
Registry installation and hosted CI remain unverified.
