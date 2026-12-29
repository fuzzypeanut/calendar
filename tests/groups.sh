# Sourced by run-service.sh after group-sharing: shares with 200 groups that Calendar may ask about, and with one that
# it may no longer ask about, hide neither the member's own events nor what the member's group gives access to.
group_sql() {
    compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
        exec psql -X -q -v ON_ERROR_STOP=1 -d fp_calendar'
}
group_sql <<'SQL'
INSERT INTO calendars (organization_id,owner_id,id,name,color)
SELECT 'calendar-test','00000000-0000-4000-8000-00000000eeee',gen_random_uuid(),'Team ' || n,'#23716c' FROM generate_series(1,7) n;
INSERT INTO calendar_group_grants (organization_id,owner_id,calendar_id,group_id,access)
SELECT organization_id,owner_id,id,team,3 FROM (
    SELECT c.*,'a-team-' || n AS team,(n - 1) / 30 + 1 AS part FROM calendars c CROSS JOIN generate_series(1,200) n
    WHERE owner_id='00000000-0000-4000-8000-00000000eeee'
    UNION ALL SELECT c.*,'calendar-removed',7 FROM calendars c WHERE owner_id='00000000-0000-4000-8000-00000000eeee'
) AS teams WHERE name='Team ' || part;
SQL
fixture limits many-groups
group_sql <<'SQL'
DELETE FROM calendars WHERE owner_id='00000000-0000-4000-8000-00000000eeee';
SQL
