# Calendar PRDs

Product requirements for Calendar. They were moved here from the [platform repository](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/README.md) on 2026-12-22; their earlier history is there.

## Open

None.

## Noted for after 1.0

No PRD yet; take a number from the platform index when the work starts.

- **Shorten the journal of changes and old reservations.** `calendar_event_changes` keeps one row for each change of an
  event, share, calendar or reservation, and `calendar_bookings` keeps past and cancelled reservations. Nothing deletes
  them, except a purge of the whole organization. Measured in PostgreSQL with indexes: about 640 bytes for a delivered
  change and 360 bytes for a reservation. With 10 changes on each of 250 working days and 100 reservations (an
  assumption, not a measurement of real use), a member adds about 1.6 MB a year, and 1,000 members 1.6 GB. A device that
  causes 100 changes every day adds about 23 MB a year. The journal also answers repeated requests and dates exported
  events, and the service itself may not delete from it, so shortening it needs a maintenance step with an age limit.
- **Encrypt subscription addresses.** An address can contain a secret token and is stored as entered, so it is in
  backups too. It is not shown again and not logged. Encryption needs a key that the platform provides and rotates.
- **Ask Authorization before the transaction when one calendar is read or changed.** The general view already does. For
  one calendar that is shared with groups, a database connection is held while Authorization answers.

## Done

- [0012-2 Calendar increment 2: organize and share](Done/0012-2-calendar-organize-and-share.md)
- [0012-3 Calendar increment 3: plan with others](Done/0012-3-calendar-plan-with-others.md)
- [0012-4 Calendar increment 4: interoperate](Done/0012-4-calendar-interoperate.md)
- [0012 Native Calendar](Done/0012-calendar-proposal.md)
- [0056 Google Calendar and Outlook Calendar migration](Done/0056-calendar-provider-migration.md)
- [0057 Enterprise Calendar resource booking](Done/0057-calendar-resource-booking.md)
- [0070 Calendar: settings levels](Done/0070-calendar-settings-levels.md)

## Conventions

- `Todo/` holds open PRDs and `Done/` holds closed ones. A PRD moves to `Done/` when its implementation is complete and its CI verification passes.
- Numbers are shared by all FuzzyPeanut repositories. Take the next free one from the [platform index](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/README.md), which also holds the execution order, and add an entry there.
- PRDs that concern the platform or several applications stay in the platform repository.
- PRDs written before the move name files by their platform path. `components/calendar/` there is the root of this repository.

Calendar sends invitations through the [Mail scheduling contract](https://github.com/fuzzypeanut/mail/blob/main/prds/Done/mail-calendar-delivery.md), which Mail owns.
