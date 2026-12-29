# Sourced by run-service.sh with CALENDAR_LIMIT_TEST=1. The rows that would take too many requests come from SQL, as
# the migration role.
calendar_sql() {
    compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
        crowded=$(cat /fixture/crowded-calendar 2>/dev/null || true)
        exec psql -X -q -v ON_ERROR_STOP=1 -v crowded="$crowded" \
            -v actor=bffffa2f-48e8-4113-9d7c-d0c24c34b64e -v other=46de3c9a-04d8-41ce-a54e-dde67e4dcbac -d fp_calendar'
}
fixture limits shares-prepare
calendar_sql <<'SQL'
INSERT INTO calendar_events (organization_id,owner_id,id,calendar_id,details,all_day)
SELECT 'calendar-test',:'actor',gen_random_uuid(),:'crowded',
    jsonb_build_object('title','Crowd','description','','location','','calendarId',:'crowded',
        'when',jsonb_build_object('kind','allDay','start','2026-12-09','end','2026-12-10')),
    daterange('2026-12-09','2026-12-10')
FROM generate_series(1,2001);
SQL
fixture limits shares
calendar_sql <<'SQL'
DELETE FROM calendar_events WHERE calendar_id=:'crowded';
INSERT INTO calendars (organization_id,owner_id,id,name,color)
SELECT 'calendar-test',owner::uuid,gen_random_uuid(),name,'#23716c'
FROM (SELECT '00000000-0000-4000-8000-00000000aaaa' AS owner,'Many ' || n AS name FROM generate_series(1,100) n
      UNION ALL SELECT '00000000-0000-4000-8000-00000000bbbb','Second sharer') AS added;
INSERT INTO calendar_grants (organization_id,owner_id,calendar_id,grantee_id,access)
SELECT organization_id,owner_id,id,:'other',3 FROM calendars WHERE owner_id::text LIKE '00000000-0000-4000-8000-00000000____';
INSERT INTO calendar_events (organization_id,owner_id,id,calendar_id,details,all_day)
SELECT c.organization_id,c.owner_id,gen_random_uuid(),c.id,
    jsonb_build_object('title',CASE WHEN c.name='Second sharer' THEN 'Of another sharer' ELSE 'One of many' END,
        'description','','location','','calendarId',c.id,
        'when',jsonb_build_object('kind','allDay','start','2026-12-09','end','2026-12-10')),
    daterange('2026-12-09','2026-12-10')
FROM calendars c CROSS JOIN generate_series(1,30) WHERE c.owner_id::text LIKE '00000000-0000-4000-8000-00000000____';
SQL
fixture limits many-shares
calendar_sql <<'SQL'
DELETE FROM calendar_events WHERE owner_id::text LIKE '00000000-0000-4000-8000-00000000____';
DELETE FROM calendars WHERE owner_id::text LIKE '00000000-0000-4000-8000-00000000____';
-- Quotation marks take twice their length in an answer.
INSERT INTO calendars (organization_id,owner_id,id,name,color)
SELECT 'calendar-test','00000000-0000-4000-8000-00000000cccc',gen_random_uuid(),name,'#23716c'
FROM (SELECT 'Heavy ' || n AS name FROM generate_series(1,8) n UNION ALL SELECT 'Too heavy') AS added;
INSERT INTO calendar_grants (organization_id,owner_id,calendar_id,grantee_id,access)
SELECT organization_id,owner_id,id,:'other',3 FROM calendars WHERE owner_id='00000000-0000-4000-8000-00000000cccc';
INSERT INTO calendar_events (organization_id,owner_id,id,calendar_id,details,all_day)
SELECT c.organization_id,c.owner_id,gen_random_uuid(),c.id,
    jsonb_build_object('title','Heavy event','description',repeat('"',8192),'location','','calendarId',c.id,
        'when',jsonb_build_object('kind','allDay','start','2026-12-09','end','2026-12-10')),
    daterange('2026-12-09','2026-12-10')
FROM calendars c CROSS JOIN generate_series(1,100) n
WHERE c.owner_id='00000000-0000-4000-8000-00000000cccc' AND (n<=5 OR c.name='Too heavy');
SQL
fixture limits heavy-shares
# 40 calendars with 990 changed occurrences each, whose texts are as long as a member can store: first all in the past,
# then all within the range.
calendar_sql <<'SQL'
INSERT INTO calendars (organization_id,owner_id,id,name,color)
SELECT 'calendar-test','00000000-0000-4000-8000-00000000dddd',gen_random_uuid(),'Changed ' || n,'#23716c' FROM generate_series(1,40) n;
INSERT INTO calendar_grants (organization_id,owner_id,calendar_id,grantee_id,access)
SELECT organization_id,owner_id,id,:'other',3 FROM calendars WHERE owner_id='00000000-0000-4000-8000-00000000dddd';
INSERT INTO calendar_events (organization_id,owner_id,id,calendar_id,details,all_day)
SELECT organization_id,owner_id,gen_random_uuid(),id,
    jsonb_build_object('title','Changed series','description',repeat(U&'\+01F4C5',8192),'location','','calendarId',id,
        'when',jsonb_build_object('kind','allDay','start',date '2026-12-07' - 360,'end',date '2026-12-07' - 359),
        'repeat',jsonb_build_object('frequency','daily','interval',1,'end',jsonb_build_object('kind','count','count',360))),
    daterange(date '2026-12-07' - 360,date '2026-12-07' - 359)
FROM calendars CROSS JOIN generate_series(1,3) WHERE owner_id='00000000-0000-4000-8000-00000000dddd';
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date,details,all_day)
SELECT organization_id,owner_id,id,day,(details - 'repeat') || jsonb_build_object(
    'when',jsonb_build_object('kind','allDay','start',day,'end',day + 1)),daterange(day,day + 1)
FROM calendar_events CROSS JOIN LATERAL (SELECT date '2026-12-07' - item AS day FROM generate_series(1,330) AS item) AS dates
WHERE owner_id='00000000-0000-4000-8000-00000000dddd';
SQL
fixture limits changed-shares past
calendar_sql <<'SQL'
UPDATE calendar_event_overrides SET all_day='[2026-12-09,2026-12-10)',
    details=details || '{"when":{"kind":"allDay","start":"2026-12-09","end":"2026-12-10"}}'
WHERE owner_id='00000000-0000-4000-8000-00000000dddd';
SQL
fixture limits changed-shares now
[[ "$(docker inspect -f '{{.State.Running}} {{.State.OOMKilled}} {{.RestartCount}}' "$project-api")" == 'true false 0' ]] ||
    { echo 'FAIL Calendar ended while it read the changed occurrences of shared calendars'; exit 1; }
calendar_sql <<'SQL'
DELETE FROM calendar_events WHERE owner_id='00000000-0000-4000-8000-00000000dddd';
DELETE FROM calendars WHERE owner_id='00000000-0000-4000-8000-00000000dddd';
SQL
calendar_sql <<'SQL'
DELETE FROM calendar_events WHERE owner_id='00000000-0000-4000-8000-00000000cccc';
DELETE FROM calendars WHERE owner_id='00000000-0000-4000-8000-00000000cccc';
CREATE TEMPORARY TABLE invited (title text, day date, rule jsonb);
INSERT INTO invited SELECT 'Past ' || n, current_date - 10 - n, NULL FROM generate_series(1,130) n;
INSERT INTO invited SELECT 'Ahead ' || n, current_date + n, NULL FROM generate_series(1,130) n;
INSERT INTO invited VALUES
    ('Past series', current_date - 60, '{"frequency":"weekly","interval":1,"end":{"kind":"count","count":3}}'),
    ('Past until', current_date - 60, jsonb_build_object('frequency','daily','interval',1,'end',
        jsonb_build_object('kind','date','date',current_date - 30))),
    ('Running series', current_date - 60, '{"frequency":"weekly","interval":1,"end":{"kind":"never"}}'),
    ('Moved occurrence', current_date - 61, '{"frequency":"daily","interval":1,"end":{"kind":"count","count":3}}'),
    ('Leap series', '2020-02-29', '{"frequency":"yearly","interval":1,"end":{"kind":"count","count":3}}');
INSERT INTO calendar_events (organization_id,owner_id,id,details,all_day)
SELECT 'calendar-test',:'actor',gen_random_uuid(),jsonb_strip_nulls(jsonb_build_object('title',title,'description','',
        'location','','when',jsonb_build_object('kind','allDay','start',day,'end',day + 1),'repeat',rule,
        'attendees',jsonb_build_array(jsonb_build_object('email','member@example.test','role','required','accountId',:'other')))),
    daterange(day,day + 1)
FROM invited;
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date,details,all_day)
SELECT organization_id,owner_id,id,current_date - 60,details - 'repeat',daterange(current_date + 5,current_date + 6)
FROM calendar_events WHERE details->>'title'='Moved occurrence';
SQL
fixture limits invitations
calendar_sql <<'SQL'
DELETE FROM calendar_events WHERE owner_id=:'actor' AND details ? 'attendees'
    AND (details->>'title' ~ '^(Past|Ahead) ' OR details->>'title' IN ('Running series','Moved occurrence','Leap series'));
SQL
source tests/stored.sh
