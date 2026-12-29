# Sourced by run-service.sh with CALENDAR_LIMIT_TEST=1, after limits.sh: how much a calendar and a member may hold.
fixture limits stored-prepare
full=$(compose exec -T postgres cat /fixture/full-calendar)
second=$(compose exec -T postgres cat /fixture/second-calendar)
fill() { # fill CALENDAR COUNT
    calendar_sql <<SQL
INSERT INTO calendar_events (organization_id,owner_id,id,calendar_id,details,all_day)
SELECT 'calendar-test',:'other',gen_random_uuid(),'$1',
    jsonb_build_object('title','Filler','description','','location','','calendarId','$1',
        'when',jsonb_build_object('kind','allDay','start','2031-01-01','end','2031-01-02')),
    daterange('2031-01-01','2031-01-02')
FROM generate_series(1,$2);
SQL
}
fill "$full" 9995
fixture limits stored-calendar
fill "$second" 9999
fixture limits stored-member
calendar_sql <<SQL
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date)
SELECT organization_id,owner_id,id,date '2031-01-01' + n FROM (
    SELECT organization_id,owner_id,id FROM calendar_events WHERE calendar_id='$second' AND details->>'title'='Filler'
    ORDER BY id LIMIT 200) AS filler CROSS JOIN generate_series(1,100) n;
SQL
fixture limits stored-exceptions
calendar_sql <<SQL
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date)
SELECT organization_id,owner_id,id,date '2032-01-01' + n FROM (
    SELECT organization_id,owner_id,id FROM calendar_events WHERE calendar_id='$second' AND details->>'title'='Filler'
    ORDER BY id LIMIT 200) AS filler CROSS JOIN generate_series(1,100) n LIMIT 19999;
SQL
fixture limits stored-cancelled
calendar_sql <<SQL
DELETE FROM calendar_events WHERE calendar_id IN ('$full','$second');
INSERT INTO calendar_resources (organization_id,id,name,kind,open,max_minutes,advance_days,max_occurrences)
VALUES ('calendar-test','00000000-0000-4000-8000-00000000dddd','Limit room','room',true,60,366,1);
INSERT INTO calendar_bookings (organization_id,resource_id,id,actor_id,schedule)
SELECT 'calendar-test','00000000-0000-4000-8000-00000000dddd',gen_random_uuid(),:'other','{}' FROM generate_series(1,499 - (SELECT count(DISTINCT b.id) FROM calendar_bookings b JOIN calendar_booking_slots s
    ON (s.organization_id,s.resource_id,s.booking_id)=(b.organization_id,b.resource_id,b.id)
    WHERE b.actor_id=:'other' AND b.cancelled_at IS NULL AND s.ends_at > now()));
INSERT INTO calendar_booking_slots (organization_id,resource_id,booking_id,starts_at,ends_at)
SELECT organization_id,resource_id,id,at,at + interval '10 minutes' FROM (
    SELECT *,date_trunc('hour',now()) + interval '30 days' + row_number() OVER (ORDER BY id) * interval '10 minutes' AS at
    FROM calendar_bookings WHERE resource_id='00000000-0000-4000-8000-00000000dddd') AS filler;
SQL
fixture limits stored-bookings
calendar_sql <<'SQL'
DELETE FROM calendar_bookings WHERE resource_id='00000000-0000-4000-8000-00000000dddd';
DELETE FROM calendar_resources WHERE id='00000000-0000-4000-8000-00000000dddd';
SQL
