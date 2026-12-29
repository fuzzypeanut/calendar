# PRD 0098, sourced by run-service.sh: subscriptions follow the owner's current access to Calendar. Two replicas run on the
# same database. Each withdrawal is timed by the database's clock, from its commit to the last refresh that was stored.
calendar_sql() { compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
    exec psql -XqAt -v ON_ERROR_STOP=1 -d fp_calendar'; }
authority_sql() { compose exec -T postgres sh -ec 'export PGUSER=fp_authorization_migration PGPASSWORD="$(cat /fixture/first-migration)"
    exec psql -XqAt -v ON_ERROR_STOP=1 -d fp_authorization'; }
owner=bffffa2f-48e8-4113-9d7c-d0c24c34b64e
access_policy() {
    local revision
    revision=$(authority_sql <<<"SELECT revision FROM organization_policy WHERE organization_id='calendar-test'")
    command_as_migrator authorization "$authorization" install-policy calendar-test calendar-test "$revision" "/fixture/policy-access-$1" >/dev/null
}
# When the last policy was committed (its transaction began just before).
committed() { authority_sql <<<"SELECT extract(epoch FROM max(occurred_at)) FROM policy_operator_journal WHERE organization_id='calendar-test'"; }
clock() { calendar_sql <<<"SELECT extract(epoch FROM clock_timestamp())"; }
row() { calendar_sql <<<"SELECT $1 FROM calendar_subscriptions WHERE owner_id='$owner'"; }
# Everything is due all the time, so that only access decides whether a refresh runs.
due() { calendar_sql <<<"UPDATE calendar_subscriptions SET next_refresh=now() WHERE owner_id='$owner' AND fence IS NULL"; }
soon() { calendar_sql <<<"UPDATE calendar_subscriptions SET checked_at=checked_at-interval '1 minute' WHERE denied_at IS NOT NULL"; }
expect() { [[ "$2" == "$3" ]] || { echo "FAIL $1: expected '$3', found '$2'"; row '*'; docker logs --tail 20 "$project-api"; exit 1; }; }
# refreshed_after TIME SECONDS: wait for a refresh stored after TIME.
refreshed_after() {
    local end=$((SECONDS + $2))
    while ((SECONDS < end)); do
        due
        [[ "$(row "refreshed_at > to_timestamp($1)")" != t ]] || return 0
        sleep .5
    done
    return 1
}
fixture subscription-access policies
fixture subscription-access add
docker run -d --name "$project-second" --network "$network" --read-only --cap-drop ALL --security-opt no-new-privileges \
    -v "$root/client:/run/fp/workload:ro" -v "$root/client:/fixture:ro" "${egress[@]}" "$CALENDAR_IMAGE" >/dev/null
access_policy current
refreshed_after "$(clock)" 30 || { echo 'FAIL the subscription was never refreshed'; docker logs --tail 20 "$project-api"; exit 1; }
events=$(calendar_sql <<<"SELECT count(*) FROM calendar_events e JOIN calendar_subscriptions s USING (organization_id,owner_id,calendar_id) WHERE owner_id='$owner'")

# Too much or too slowly: the refresh fails and the last calendar stays.
for feed in large endless stalled; do
    before=$(row refreshed_at)
    calendar_sql <<<"UPDATE calendar_subscriptions SET source='https://fp-client:10443/$feed.ics',fence=NULL,next_refresh=now(),last_error=NULL WHERE owner_id='$owner'"
    for _ in $(seq 1 40); do [[ "$(row 'last_error IS NOT NULL')" != t ]] || break; sleep 1; done
    expect "the refresh from the $feed feed" "$(row last_error)" downloadFailed
    expect "the last good refresh after the $feed feed" "$(row refreshed_at)" "$before"
    expect "the calendar after the $feed feed" \
        "$(calendar_sql <<<"SELECT count(*) FROM calendar_events e JOIN calendar_subscriptions s USING (organization_id,owner_id,calendar_id) WHERE owner_id='$owner'")" "$events"
done
sent=$(docker logs "$project-feed" 2>&1 | awk '$1=="SENT" && $2=="/endless.ics" {print $3}')
[[ "$sent" =~ ^[0-9]+$ ]] && ((sent < 16 * 1024 * 1024)) || { echo "FAIL the endless feed sent '$sent' bytes"; exit 1; }
calendar_sql <<<"UPDATE calendar_subscriptions SET source='https://fp-client:10443/calendar.ics' WHERE owner_id='$owner'"
refreshed_after "$(clock)" 40 || { echo 'FAIL no refresh after the bad feeds'; exit 1; }
echo "PASS an oversized feed, announced or not ($sent of 67108864 bytes sent), and one slower than 12 seconds fail, and the last calendar stays"

withdraw() { case $1 in
    account) fixture subscription-access disable; docker restart -t 1 "$project-identity" >/dev/null ;;
    *) access_policy "$1" ;;
esac; }
restore() { case $1 in
    account) fixture subscription-access enable; docker restart -t 1 "$project-identity" >/dev/null ;;
    *) access_policy current ;;
esac; }
for reason in grant member denied organization account; do
    # Identity stops at the start of its restart, so that is when the account counts as disabled.
    at=$(clock)
    withdraw "$reason"
    if [[ "$reason" != account ]]; then at=$(committed); fi
    for _ in $(seq 1 24); do due; sleep .5; done
    last=$(row "round(greatest(0, extract(epoch FROM refreshed_at) - $at)::numeric, 1)")
    expect "a refresh more than 5 seconds after withdrawing ($reason)" "$(row "extract(epoch FROM refreshed_at) - $at <= 5")" t
    expect "the denial after withdrawing ($reason)" "$(row "denied_at IS NOT NULL AND last_error IS NULL")" t
    expect "the retained calendar after withdrawing ($reason)" \
        "$(calendar_sql <<<"SELECT count(*) FROM calendar_events e JOIN calendar_subscriptions s USING (organization_id,owner_id,calendar_id) WHERE owner_id='$owner'")" "$events"
    restore "$reason"
    at=$(clock)
    # Once at its natural pace, then without the wait of up to a minute.
    if [[ "$reason" != grant ]]; then soon; fi
    refreshed_after "$at" 90 || { echo "FAIL no refresh after access returned ($reason)"; exit 1; }
    expect "the denial after access returned ($reason)" "$(row "denied_at IS NULL")" t
    echo "MEASURED $reason: last refresh $last s after the withdrawal, first one $(row "round((extract(epoch FROM refreshed_at) - $at)::numeric, 1)") s after its return"
done
[[ "$(docker logs "$project-api" 2>&1 | grep -c 'subscriptions are paused for 1 member(s)')" -ge 1 ]] || { echo 'FAIL the log does not say that subscriptions are paused'; exit 1; }
# grep reads to the end: with -q it stops at the first match, docker logs fails, and pipefail turns a match into none.
! docker logs "$project-api" 2>&1 | grep "$owner" >/dev/null || { echo 'FAIL the log names a member'; exit 1; }
echo 'PASS every withdrawal stops refreshes within 5 seconds on two replicas, keeps the calendar, is logged without names, and ends when access returns'

# Access ends while a download runs. Starting the installer of a policy can take longer than Calendar waits for a feed, so it
# starts first. Its policy file is a named pipe: opening it for writing waits until the installer reads, and the policy goes
# through only when the gate opens. The feed holds the download until then.
coproc gate { compose exec -T postgres sh -ec 'exec 3>/fixture/policy-access-gate; echo ready; read -r _; cat /fixture/policy-access-grant >&3'; }
gate_done=$gate_PID
access_policy gate &
installer=$!
read -r -t 120 _ <&"${gate[0]}" || { echo 'FAIL the installer did not read its policy'; exit 1; }
exec {feed_log}< <(docker logs -f "$project-feed" 2>&1)
before=$(calendar_sql <<<"UPDATE calendar_subscriptions SET source='https://fp-client:10443/held.ics',fence=NULL,next_refresh=now() WHERE owner_id='$owner' RETURNING refreshed_at")
line=
while [[ "$line" != HELD ]]; do
    read -r -t 60 line <&"$feed_log" || { echo 'FAIL the held download did not start'; exit 1; }
done
echo open >&"${gate[1]}"
exec {feed_log}<&-
wait "$installer"
wait "$gate_done"
dropped="fence IS NULL AND next_refresh<=now() AND denied_at IS NOT NULL AND last_error IS NULL"
for _ in $(seq 1 60); do [[ "$(row "$dropped")" != t ]] || break; sleep .5; done
expect 'a slow download whose owner lost access' "$(row "$dropped")" t
expect 'the last refresh of a slow download' "$(row refreshed_at)" "$before"
calendar_sql <<<"UPDATE calendar_subscriptions SET source='https://fp-client:10443/slow.ics' WHERE owner_id='$owner'"
access_policy current
soon
at=$(clock)
for _ in $(seq 1 50); do [[ "$(row "refreshed_at > to_timestamp($at)")" != t ]] || break; sleep 1; done
expect 'the slow download after access returned' "$(row "refreshed_at > to_timestamp($at)")" t
echo 'PASS a download from a slow server is dropped when access ends, without a result'

# The same while Authorization hangs: the download ends with the last "yes", not with the open question. A dropped download is
# due again at once, so next_refresh says when it ended.
for pause in .3 1.1 1.9; do
    before=$(row refreshed_at)
    for _ in $(seq 1 100); do due; [[ "$(row 'fence IS NOT NULL')" != t ]] || break; sleep .1; done
    expect 'the slow download before the hang' "$(row 'fence IS NOT NULL')" t
    sleep "$pause"
    docker pause "$project-authorization" >/dev/null
    at=$(clock)
    access_policy grant
    sleep 7
    expect "a slow download while Authorization hangs ($pause)" "$(row "fence IS NULL AND last_error IS NULL AND extract(epoch FROM next_refresh) - $at BETWEEN 0 AND 4.7")" t
    expect "the last refresh while Authorization hangs ($pause)" "$(row refreshed_at)" "$before"
    echo "MEASURED hang after $pause s: the download ended $(row "round((extract(epoch FROM next_refresh) - $at)::numeric, 1)") s after Authorization's last possible answer"
    access_policy current
    docker unpause "$project-authorization" >/dev/null
    for _ in $(seq 1 60); do [[ "$(row "refreshed_at > to_timestamp($at)")" != t ]] || break; sleep 1; done
    expect "the slow download after the hang ($pause)" "$(row "refreshed_at > to_timestamp($at)")" t
done
calendar_sql <<<"UPDATE calendar_subscriptions SET source='https://fp-client:10443/calendar.ics' WHERE owner_id='$owner'"
echo 'PASS a download from a slow server ends in time even when access ends while Authorization hangs'

# Another replica's lock holds the refresh between the platform's "yes" and the claim, until long after access has ended. The
# session that makes the refresh due also takes the lock at once, and keeps it until it is told to end, however slow the
# machine is.
coproc lock { calendar_sql; }
lock_done=$lock_PID
cat >&"${lock[1]}" <<SQL
SET idle_in_transaction_session_timeout=0;
UPDATE calendar_subscriptions SET denied_at=now()-interval '1 hour',checked_at=now()-interval '1 hour',fence=NULL,next_refresh=now()+interval '2 seconds' WHERE owner_id='$owner';
BEGIN;
SELECT FROM calendar_subscriptions WHERE owner_id='$owner' FOR UPDATE;
SQL
for _ in $(seq 1 60); do [[ "$(calendar_sql <<<'SELECT count(*)>0 FROM pg_locks WHERE NOT granted')" != t ]] || break; sleep .2; done
expect 'a refresh that waits for the lock' "$(calendar_sql <<<'SELECT count(*)>0 FROM pg_locks WHERE NOT granted')" t
access_policy grant
at=$(committed)
sleep 10
printf 'COMMIT;\n\\q\n' >&"${lock[1]}"
wait "$lock_done"
sleep 6
expect 'requests to the feed after a wait for a lock' "$(docker logs "$project-feed" 2>&1 | awk -v at="$at" '$1=="GET" && $2>at' | wc -l)" 0
expect 'the owner after a wait for a lock' "$(row 'fence IS NULL AND denied_at IS NOT NULL AND last_error IS NULL')" t
access_policy current
soon
refreshed_after "$(clock)" 60 || { echo 'FAIL no refresh after the wait for a lock'; exit 1; }
echo 'PASS a refresh that waited for a lock until its owner had lost access does not contact the server'

for service in identity authorization; do
    docker pause "$project-$service" >/dev/null
    at=$(clock)
    for _ in $(seq 1 30); do due; sleep .5; done
    expect "refreshes while $service does not answer" "$(row "extract(epoch FROM refreshed_at) - $at <= 5")" t
    expect "a denial while $service does not answer" "$(row 'denied_at IS NULL')" t
    docker unpause "$project-$service" >/dev/null
    at=$(clock)
    refreshed_after "$at" 40 || { echo "FAIL no refresh after $service returned"; exit 1; }
    echo "MEASURED $service: first refresh $(row "round((extract(epoch FROM refreshed_at) - $at)::numeric, 1)") s after it returned"
done
echo 'PASS without an answer from Identity or Authorization nothing is refreshed, and nobody is recorded as denied'

# 150 strangers whose subscriptions are due before the owner's.
calendar_sql >/dev/null <<'SQL'
WITH people AS (SELECT gen_random_uuid() AS owner, gen_random_uuid() AS calendar FROM generate_series(1,150)),
     made AS (INSERT INTO calendars (organization_id,owner_id,id,name,color) SELECT 'calendar-test',owner,calendar,'Stranger','#23716c' FROM people)
SELECT count(*) FROM people;
WITH made AS (SELECT organization_id,owner_id,id FROM calendars WHERE name='Stranger')
INSERT INTO calendar_subscriptions (organization_id,owner_id,calendar_id,source,interval_minutes,next_refresh)
    SELECT organization_id,owner_id,id,'https://fp-client:10443/calendar.ics',15,now()-interval '1 day' FROM made;
SQL
at=$(clock)
refreshed_after "$at" 40 || { echo 'FAIL 150 owners without access kept the owner from being refreshed'; exit 1; }
expect 'owners without access' "$(calendar_sql <<<"SELECT count(*), count(denied_at), count(refreshed_at) FROM calendar_subscriptions WHERE owner_id<>'$owner'")" '150|150|0'
calendar_sql <<<"DELETE FROM calendar_subscriptions WHERE owner_id<>'$owner'; DELETE FROM calendars WHERE name='Stranger'"
echo 'PASS more than 100 owners without access are all denied and do not hold up the others'

fixture subscription-access remove
docker rm -f "$project-second" >/dev/null
