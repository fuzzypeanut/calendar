# Sourced by run-service.sh with CALENDAR_LIMIT_TEST=1: what the platform's Audit receives.
audit_count() { # audit_count ACTION
    compose exec -T postgres sh -ec 'export PGUSER=fp_audit_runtime PGPASSWORD="$(cat /fixture/third-runtime)"
        exec psql -XAt -v ON_ERROR_STOP=1 -v action="$1" -d fp_audit' sh "org.fuzzypeanut.calendar.$1" <<'SQL'
SELECT count(*) FROM audit_record WHERE organization='calendar-test' AND payload->>'action'=:'action';
SQL
}
# The service may mark a delivery and nothing else.
[[ "$(compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_r PGPASSWORD="$(cat /fixture/second-runtime)"
    exec psql -XAt -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL'
SELECT NOT has_table_privilege('calendar_event_changes', 'UPDATE, DELETE, TRUNCATE')
    AND NOT has_column_privilege('calendar_event_changes', 'operation', 'UPDATE')
    AND has_column_privilege('calendar_event_changes', 'audit_delivered_at', 'UPDATE')
    AND has_table_privilege('calendar_event_changes', 'INSERT');
SQL
)" == t ]]
echo 'PASS the service cannot alter or delete a recorded change'
# A delivered record comes back with other contents, which Audit refuses. It is the oldest one.
calendar_sql <<'SQL'
UPDATE calendar_event_changes SET audit_delivered_at=NULL,changed_at='2000-01-01' WHERE audit_id=(
    SELECT audit_id FROM calendar_event_changes WHERE audit_delivered_at IS NOT NULL LIMIT 1);
SQL
before=$(audit_count calendar.create)
fixture limits audited
created=0
for _ in $(seq 1 30); do
    created=$(audit_count calendar.create)
    if [[ "$created" -gt "$before" ]]; then break; fi
    sleep 1
done
[[ "$created" -gt "$before" ]]
[[ "$(audit_count settings.server.update)" -ge 1 && "$(audit_count settings.organization.update)" -ge 1 ]]
calendar_sql <<'SQL'
DO $$ BEGIN
    ASSERT (SELECT count(*) FROM calendar_event_changes WHERE audit_refused_at IS NOT NULL AND audit_delivered_at IS NULL) = 1;
END $$;
SQL
echo 'PASS new calendars and changed policies reach Audit, and a refused record delays no other'
