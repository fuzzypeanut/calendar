# Sourced by run-service.sh with CALENDAR_LIMIT_TEST=1: requests that give up while the database makes them wait, whose
# statements then fail at the time limit for locks, cost none of the pool's 8 connections.
resource_sql() {
    compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
        exec psql -XAt -v ON_ERROR_STOP=1 -d fp_calendar'
}
hold_resources() { # hold_resources SECONDS: nobody can read the resources meanwhile
    resource_sql <<<"BEGIN; LOCK TABLE calendar_resources IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep($1); COMMIT;" >/dev/null &
    holder=$!
    for _ in $(seq 1 100); do [[ "$(resource_locks true)" == 0 ]] || return 0; sleep .2; done
    echo 'FAIL the table was not locked'; exit 1
}
resource_locks() { # resource_locks GRANTED
    resource_sql <<<"SELECT count(DISTINCT pid) FROM pg_locks
        WHERE relation='calendar_resources'::regclass AND granted=$1 AND (NOT granted OR mode='AccessExclusiveLock')"
}
hold_resources 45
fixture limits give-up
wait "$holder"
# One connection is enough to answer again. All 8 wait at the table at the same time.
hold_resources 20
fixture limits give-up &
asking=$!
waiting=0
while kill -0 "$holder" 2>/dev/null; do
    now=$(resource_locks false)
    if ((now > waiting)); then waiting=$now; fi
    sleep .3
done
wait "$asking"
[[ "$waiting" == 8 ]] || { echo "FAIL $waiting of 8 database connections are left"; exit 1; }
wait "$holder" || true
echo 'PASS Calendar keeps all its database connections after requests that gave up on a blocked database'
