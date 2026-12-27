# Calendar PRDs

Product requirements for Calendar. They were moved here from the [platform repository](https://github.com/fuzzypeanut/fuzzypeanut/blob/main/prds/README.md) on 2026-12-22; their earlier history is there.

## Open

None.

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
