# PRD 0070 — Calendar: settings levels

Status: **In progress.** Applies [server, organization and personal settings (0066)](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/Todo/0066-settings-levels.md) to Calendar. The [Calendar PRD](../Done/0012-calendar-proposal.md) holds the shared context.

## Current state

Calendar resolves working hours from the server, organization and member in its PostgreSQL database. The current-time indicator stays personal.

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

The first increment used the built-in schedule for inherited hours. The managed settings increment below adds organization and server resolution.

On 2026-12-26, `bash tests/compat.sh pinned service` passed against platform
`7a544f2fa257a064e6289658fcb2cdf419e712e7`, including migration and preference tests.
`docker build -f Web.Dockerfile --target browser .` passed the Chromium reset fixture.
Registry installation and hosted CI remain unverified.

## Managed settings and diagnosis

| Criterion | Implementation | Regression check |
| --- | --- | --- |
| K-1 | Signed personal route admits GET, PUT and POST. Settings v1 implements all five paths with delegated permission checks, scoped revisions and replay receipts. | `tests/manifest.sh`, `tests/settings_contract.py` and `tests/service.py` |
| K-2 | Resolve override layers under a shared server policy lock. Preserve dormant choices on both higher-level locks and reject conflicting writes through either API. | `settings_levels` exercises changes, resets, nested locks, unlocking and indicator-only updates. |
| K-3 | Return the effective hours from the existing preferences endpoint. Refresh before opening the dialog or suggesting meetings. | `tests/browser.mjs` checks both the personal and inherited meeting start times. |
| K-4 | Reset the personal hours in one action. With a lock in force, explain the source, disable the time fields and allow changing only the indicator. | Chromium and service tests |
| K-5 | Check separate diagnosis permission and organization membership before reading the target. Return only the effective hours and indicator. Record metadata in an append-only table. | `tests/service.py` compares complete responses. `tests/run-service.sh` checks the audit rows and runtime privileges. |
| K-6 | Migration 0015 keeps stored values, including an explicit false indicator, and starts existing preferences at revision zero. | `tests/storage.sql` upgrades an existing member through 0014 and 0015. |

### Upgrade from browser-only preferences

Older Calendar versions kept the hours in the browser. The preferences endpoint marks a member without a saved row as `unsaved`, so the browser still imports that earlier choice when managed hours already apply. Provisional, the more restrictive reading of K-2: while an administrator's lock is in force nothing is imported and the choice stays in the browser. If the member saves the indicator under the lock, a personal row exists from then on and the browser choice is no longer imported. `tests/service.py` and `tests/browser.mjs` cover the import with managed hours, and `tests/browser.mjs` the lock.

One Calendar deployment serves the organization in its configuration. `tests/service.py` checks that every settings route refuses a delegation for another organization, including the administrator's.

The text override uses two local 24-hour times in `HH:MM-HH:MM` form. With no selected value, settings v1 returns null and scheduling uses 09:00–17:00. A managed schedule applies to a new member before that member stores anything. Settings readers and writers share the same personal row as the original preferences API.

### Local verification on 2026-12-26

- The pinned AMD64 Rust build and all 16 unit tests passed. `bash tests/run-storage.sh` preserved the previous schedule and indicator at revision zero.
- `docker build -f Web.Dockerfile --target browser .` passed with zero Svelte errors or warnings. The production bundle printed a Rollup annotation warning. Chromium checked a personal meeting slot, the inherited slot, lock source and indicator-only saving.
- `tests/manifest.sh` validated the built module with the pinned platform schema and the Contacts contract. The route check requires PUT in addition to the original methods.
- The mTLS service run passed the new settings tests against PostgreSQL and real Authorization. The pinned platform settings fixtures and validation of live PUTs, snapshots, effective responses and diagnoses passed. Two simultaneous personal writes at the same revision produced one accepted update and one stale refusal. The runtime could neither change nor erase the diagnosis rows or receipts.
- The local Docker daemon could not assemble the final scratch layers after compilation. The service test used the current Calendar binary and Authorization compiled at the pinned platform commit, mounted read-only into an existing test image, with a prebuilt Audit service. The normal image assembly, Registry installation, deployed multi-organization behavior and hosted CI remain unverified.
