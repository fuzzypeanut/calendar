\set ON_ERROR_STOP on
\ir ../migrations/0001_personal_events.sql
\ir ../migrations/0002_audit_delivery.sql
\ir ../migrations/0003_recurrence.sql
\ir ../migrations/0004_calendars.sql
\ir ../migrations/0005_individual_sharing.sql
\ir ../migrations/0006_group_sharing.sql
\ir ../migrations/0007_invitation_responses.sql
\ir ../migrations/0008_mail_scheduling.sql
\ir ../migrations/0009_scheduling_preferences.sql
\ir ../migrations/0010_icalendar_uids.sql
\ir ../migrations/0011_calendar_subscriptions.sql
\ir ../migrations/0012_caldav_resource_names.sql
\ir ../migrations/0013_resource_booking.sql
INSERT INTO calendar_scheduling_preferences VALUES ('upgrade', gen_random_uuid(), 600, 660, false);
\ir ../migrations/0014_inherited_hours.sql
\ir ../migrations/0015_settings.sql
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM calendar_scheduling_preferences WHERE organization_id = 'upgrade'
                   AND work_start = 600 AND work_end = 660 AND NOT show_time AND revision = 0) THEN
        RAISE EXCEPTION 'upgrade changed personal preferences';
    END IF;
    BEGIN
        UPDATE calendar_scheduling_preferences SET work_start = NULL WHERE organization_id = 'upgrade';
        RAISE EXCEPTION 'accepted incomplete working hours';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
END $$;
DELETE FROM calendar_scheduling_preferences WHERE organization_id = 'upgrade';


INSERT INTO calendar_events (organization_id, owner_id, id, details, timed)
SELECT organization, owner, gen_random_uuid(), '{}', tstzrange(start_time, start_time + interval '1 hour')
FROM (VALUES ('home', '00000000-0000-0000-0000-000000000001'::uuid),
             ('work', '00000000-0000-0000-0000-000000000001'::uuid),
             ('home', '00000000-0000-0000-0000-000000000002'::uuid)) AS scope(organization, owner)
CROSS JOIN generate_series('2024-01-01 10:00 UTC'::timestamptz, '2030-01-01 10:00 UTC', interval '1 day') AS start_time;

INSERT INTO calendar_events (organization_id, owner_id, id, details, all_day)
VALUES ('home', '00000000-0000-0000-0000-000000000001', gen_random_uuid(), '{}', daterange('2026-03-08', '2026-03-09', '[)'));
ANALYZE calendar_events;

DO $$
BEGIN
    IF (SELECT count(*) FROM calendar_events
        WHERE organization_id = 'home' AND owner_id = '00000000-0000-0000-0000-000000000001'
        AND (timed && tstzrange('2026-03-08 05:00 UTC', '2026-03-09 04:00 UTC', '[)')
             OR all_day && daterange('2026-03-08', '2026-03-09', '[)'))) != 2 THEN
        RAISE EXCEPTION 'Expected one timed and one all-day event in the scoped spring-forward range';
    END IF;
    IF EXISTS (SELECT 1 FROM calendar_events WHERE all_day && daterange('2026-03-09', '2026-03-10', '[)')) THEN
        RAISE EXCEPTION 'An exclusive all-day end was returned in the next date';
    END IF;
END $$;

EXPLAIN (ANALYZE, BUFFERS)
SELECT id, revision, details, lower(timed), upper(timed)
FROM calendar_events
WHERE organization_id = 'home' AND owner_id = '00000000-0000-0000-0000-000000000001'
AND (timed && tstzrange('2026-03-08 05:00 UTC', '2026-03-15 04:00 UTC', '[)')
     OR all_day && daterange('2026-03-08', '2026-03-15', '[)'))
ORDER BY coalesce(lower(timed) AT TIME ZONE 'UTC', lower(all_day)::timestamp), id
LIMIT 2001;
