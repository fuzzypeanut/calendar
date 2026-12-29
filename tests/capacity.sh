# Sourced by run-service.sh: a calendar whose events are too large for one answer.
compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
    exec psql -Xq -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL'
INSERT INTO calendars (organization_id,owner_id,id,name,color)
VALUES ('calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000cafe','Large fixture','#23716c'),
    ('calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000caff','Large series','#23716c'),
    ('calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000cafd','Shared series','#23716c');
INSERT INTO calendar_grants (organization_id,owner_id,calendar_id,grantee_id,access)
VALUES ('calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000cafd','46de3c9a-04d8-41ce-a54e-dde67e4dcbac',4);
INSERT INTO calendar_events (organization_id,owner_id,calendar_id,id,details,all_day)
SELECT 'calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000cafd','00000000-0000-4000-8000-00000000cafd',
    jsonb_build_object('title','Shared series','description','','location','','calendarId','00000000-0000-4000-8000-00000000cafd',
        'when',jsonb_build_object('kind','allDay','start','2026-12-01','end','2026-12-02'),
        'repeat',jsonb_build_object('frequency','daily','interval',1,'end',jsonb_build_object('kind','never'))),
    daterange('2026-12-01','2026-12-02');
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date,details,all_day)
SELECT organization_id,owner_id,id,day,(details - 'repeat') || jsonb_build_object('description',repeat(U&'\+01F4C5',8192),
    'visibility',jsonb_build_object('kind','private'),
    'when',jsonb_build_object('kind','allDay','start',day,'end',day + 1)),daterange(day,day + 1)
FROM calendar_events CROSS JOIN LATERAL (SELECT date '2026-12-01' + item AS day FROM generate_series(1,4000) AS item) AS dates
WHERE id='00000000-0000-4000-8000-00000000cafd';
INSERT INTO calendar_events (organization_id,owner_id,calendar_id,id,details,all_day)
SELECT 'calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000cafe',gen_random_uuid(),
    jsonb_build_object('title','Large fixture ' || item,'description',repeat('x',8192),'location','',
        'calendarId','00000000-0000-4000-8000-00000000cafe',
        'when',jsonb_build_object('kind','allDay','start',day,'end',day + 1)),
    daterange(day,day + 1)
FROM generate_series(0,1199) AS item CROSS JOIN LATERAL (SELECT date '2026-12-01' + item / 100 AS day) AS dates;
WITH series AS (
    INSERT INTO calendar_events (organization_id,owner_id,calendar_id,id,details,all_day)
    SELECT 'calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000caff',gen_random_uuid(),
        jsonb_build_object('title','Large series ' || item,'description',repeat('x',8192),'location','',
            'calendarId','00000000-0000-4000-8000-00000000caff',
            'when',jsonb_build_object('kind','allDay','start','2026-12-01','end','2026-12-02'),
            'repeat',jsonb_build_object('frequency','daily','interval',1,'end',jsonb_build_object('kind','count','count',20))),
        daterange('2026-12-01','2026-12-02')
    FROM generate_series(1,60) AS item RETURNING *
)
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date,details,all_day)
SELECT organization_id,owner_id,id,day,(details - 'repeat') || jsonb_build_object(
    'when',jsonb_build_object('kind','allDay','start',day,'end',day + 1)),daterange(day,day + 1)
FROM series CROSS JOIN LATERAL (SELECT date '2026-12-01' + item AS day FROM generate_series(1,11) AS item) AS dates;
SQL
fixture capacity
compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
    exec psql -Xq -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL'
DELETE FROM calendar_events WHERE calendar_id::text LIKE '00000000-0000-4000-8000-00000000caf_';
DELETE FROM calendars WHERE id::text LIKE '00000000-0000-4000-8000-00000000caf_';
SQL
