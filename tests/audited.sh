# Sourced by run-service.sh with CALENDAR_LIMIT_TEST=1: what the platform's Audit receives.
audit_count() { # audit_count ACTION
    compose exec -T postgres sh -ec 'export PGUSER=fp_audit_runtime PGPASSWORD="$(cat /fixture/third-runtime)"
        exec psql -XAt -v ON_ERROR_STOP=1 -v action="$1" -d fp_audit' sh "org.fuzzypeanut.calendar.$1" <<'SQL'
SELECT count(*) FROM audit_record WHERE organization='calendar-test' AND payload->>'action'=:'action';
SQL
}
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
echo 'PASS new calendars and changed policies reach Audit'
