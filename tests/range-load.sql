\set from random(0, 2100)
SELECT id, revision, details, lower(timed), upper(timed)
FROM calendar_events
WHERE organization_id = 'home' AND owner_id = '00000000-0000-0000-0000-000000000001'
AND (timed && tstzrange('2024-01-01 00:00 UTC'::timestamptz + :from::integer * interval '1 day',
                       '2024-01-08 00:00 UTC'::timestamptz + :from::integer * interval '1 day', '[)')
     OR all_day && daterange(date '2024-01-01' + :from::integer, date '2024-01-08' + :from::integer, '[)'))
ORDER BY coalesce(lower(timed) AT TIME ZONE 'UTC', lower(all_day)::timestamp), id
LIMIT 2001;
