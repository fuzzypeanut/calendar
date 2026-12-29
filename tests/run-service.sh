#!/usr/bin/env bash
# Disposable Calendar service suite: the real Authorization and Audit services, PostgreSQL provisioned the way
# the platform deploys it, and clearly identified test fixtures. Run it through tests/compat.sh, which fetches the
# platform pinned in compat/suite.json (FP_PLATFORM_DIR) and builds the images.
set -euo pipefail
cd "$(dirname "$0")/.."
platform=$(cd "${FP_PLATFORM_DIR:?Set FP_PLATFORM_DIR to a platform checkout, or run bash tests/compat.sh}" && pwd)
: "${CALENDAR_IMAGE:?Set CALENDAR_IMAGE to the qualified Calendar backend image}"
root=$(mktemp -d "${TMPDIR:-/tmp}/fp-calendar-service.XXXXXXXX")
project="fp-calendar-$(basename "$root" | cut -d . -f 2 | tr '[:upper:]' '[:lower:]')"
export FP_SECRETS_DIR="$root"
postgres=postgres@sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328
python=python@sha256:168d3a5d10f2152f8e8d77b6843ac82c22a846cfefeef7afdf9aa630404e82a7
authorization=${CALENDAR_AUTHORIZATION_IMAGE:?Set CALENDAR_AUTHORIZATION_IMAGE, or run bash tests/compat.sh}
audit=${CALENDAR_AUDIT_IMAGE:?Set CALENDAR_AUDIT_IMAGE, or run bash tests/compat.sh}
network="${project}_postgres"
compose_args=(-p "$project" -f "$platform/components/deploy/compose.yaml" -f "$platform/components/deploy/tests/compose.test.yaml")
if [[ -n "${CALENDAR_TEST_SUBNET:-}" ]]; then
    [[ "$CALENDAR_TEST_SUBNET" =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}/[0-9]{1,2}$ ]]
    cat >"$root/network.yaml" <<YAML
networks:
  postgres:
    ipam:
      config:
        - subnet: $CALENDAR_TEST_SUBNET
YAML
    compose_args+=(-f "$root/network.yaml")
fi
compose() { docker compose "${compose_args[@]}" "$@"; }
cleanup() {
    docker rm -f "$project-api" "$project-second" "$project-feed" "$project-authorization" "$project-audit" "$project-identity" >/dev/null 2>&1 || true
    compose down --volumes >/dev/null 2>&1 || true
    docker run --rm --network none -v "$root:/fixture" --entrypoint sh "$postgres" -ec 'find /fixture -mindepth 1 -delete'
    rmdir "$root"
}
trap cleanup EXIT
docker run --rm --network none -v "$root:/fixtures" -v "$platform/components/deploy/tests:/tests:ro" \
    --entrypoint sh "$postgres" /tests/make-fixtures.sh
target=()
fixture() {
    local script=service
    if [[ "$1" == booking ]]; then script=resource_booking; shift; fi
    if [[ "$1" == capacity ]]; then script=capacity; fi
    if [[ "$1" == limits ]]; then script=limits; shift; fi
    docker run --rm --network "$network" --user 999:999 "${target[@]}" -v "$root/client:/fixture" \
        -v "$PWD/tests:/tests:ro" "$python" python -B "/tests/$script.py" "$@"
}
compose up -d --wait postgres
fixture prepare
compose exec -T postgres sh -ec 'export PGUSER=postgres PGPASSWORD="$(cat /run/fp/admin-password)"
    sh /etc/fp/provision-db.sh authorization /fixture/first-migration /fixture/first-runtime >/dev/null
    sh /etc/fp/provision-db.sh calendar /fixture/second-migration /fixture/second-runtime application >/dev/null
    sh /etc/fp/provision-db.sh audit /fixture/third-migration /fixture/third-runtime >/dev/null'
command_as_migrator() {
    local db=$1 image=$2
    shift 2
    docker run --rm --network "$network" --user 999:999 -v "$root/client:/fixture:ro" \
        -e "FP_DATABASE_URL_FILE=/fixture/$db-migration" "$image" "$@"
}
command_as_migrator authorization "$authorization" migrate
command_as_migrator authorization "$authorization" workload-key admit calendar-test identity-fixture /fixture/identity-fixture.pub
command_as_migrator authorization "$authorization" workload-key admit calendar-test "fp.workload.$(printf '%064d' 0)" /fixture/readiness.pub
for org in calendar-test different-organization; do
    command_as_migrator authorization "$authorization" install-policy calendar-test "$org" 0 "/fixture/policy-$org"
done
command_as_migrator audit "$audit" migrate
command_as_migrator audit "$audit" workload-key admit calendar-test calendar-audit-fixture /fixture/calendar-audit-fixture.pub
if [[ -n "${CALENDAR_UPGRADE_IMAGE:-}" ]]; then
    command_as_migrator calendar "$CALENDAR_UPGRADE_IMAGE" migrate
    compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
        psql -X -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL'
INSERT INTO calendar_events (organization_id, owner_id, id, details, all_day)
VALUES ('calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-0000-0000-000000000001',
    '{"title":"Increment 1 fixture","description":"","location":"","when":{"kind":"allDay","start":"2026-01-04","end":"2026-01-05"}}',
    daterange('2026-01-04','2026-01-05'));
SQL
fi
command_as_migrator calendar "$CALENDAR_IMAGE" migrate
source "$platform/components/deploy/tests/sharing-identity-stub.sh"
# The stub mounts its script relative to the working directory, so start it from the platform checkout.
(cd "$platform" && start_sharing_identity "$root" "$project" "$network" "$postgres" "$python")
docker run -d --name "$project-authorization" --network "$network" --network-alias fp-client \
    --user 999:999 -v "$root/client:/run/fp:ro" -v "$root/client:/fixture:ro" -e FP_DATABASE_URL_FILE=/run/fp/authorization-runtime \
    -e FP_DELEGATION_ISSUER=identity-fixture -e FP_SETTINGS_GATEWAY_ISSUER=admin-gateway -e FP_SETTINGS_ADMIN_ORGANIZATION=calendar-test \
    -e FP_SHARING_DIRECTORY_ADMISSION_FILE=/run/fp/sharing-admission.json -e FP_SHARING_IDENTITY_ORIGIN=https://identity:8443 \
    -e FP_SHARING_IDENTITY_CA_FILE=/run/fp/ca.crt -e FP_SHARING_IDENTITY_KEY_FILE=/run/fp/sharing-identity.key \
    -e FP_SHARING_CURSOR_KEY_FILE=/run/fp/sharing-cursor.key \
    -e FP_GROUP_CHECK_POLICY_FILE=/fixture/group-admission.json -e FP_WORKLOAD_TRUST_FILE=/run/fp/authorization-trust -e FP_INSTALLATION_CEILING_FILE=/run/fp/ceiling "$authorization" >/dev/null
# Authorization and Audit share a fixture DNS name via the test TLS SANs. Distinct
# loopback ports in the same container network namespace keep DNS deterministic.
docker run -d --name "$project-audit" --network "container:$project-authorization" \
    --user 999:999 -v "$root/client:/run/fp:ro" -v "$root/client:/fixture:ro" -e FP_DATABASE_URL_FILE=/run/fp/audit-runtime \
    -e FP_WORKLOAD_TRUST_FILE=/run/fp/audit-trust -e FP_AUDIT_LISTEN=0.0.0.0:9443 "$audit" >/dev/null
egress=()
if [[ "${CALENDAR_SUBSCRIPTION_TEST:-0}" == 1 ]]; then
    feed_ip=$(docker inspect "$project-authorization" --format "{{(index .NetworkSettings.Networks \"$network\").IPAddress}}")
    fixture subscription-setup "$feed_ip"
    docker run -d --name "$project-feed" --network "container:$project-authorization" \
        --user 999:999 -v "$root/client:/fixture:ro" -v "$PWD/tests:/tests:ro" "$python" \
        python -B /tests/subscription_fixture.py >/dev/null
    egress=(-v "$root/client/subscription-policy.json:/run/fp/application/egress/calendar-subscriptions.json:ro")
fi
# With the memory that the package declares.
docker run -d --name "$project-api" --network "$network" --network-alias client --memory 128m --memory-swap 128m \
    --read-only --cap-drop ALL --security-opt no-new-privileges -v "$root/client:/run/fp/workload:ro" \
    -v "$root/client:/fixture:ro" "${egress[@]}" "$CALENDAR_IMAGE" >/dev/null
docker stop "$project-audit" >/dev/null
fixture changes
# Feed only synthetic settings snapshots into the pinned platform contract runner.
# No workload credentials or deployment files are mounted into this container.
docker run --rm --network bridge -v "$root/client/settings-responses.json:/responses.json:ro" \
    -v "$platform/contracts:/contracts:ro" -v "$PWD/tests:/tests:ro" "$python" sh -ec '
    pip install -q --disable-pip-version-check --no-cache-dir --require-hashes -r /tests/manifest-requirements.lock >/dev/null
    PYTHONPATH=/contracts/conformance python -B /tests/settings_contract.py'
compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_r PGPASSWORD="$(cat /fixture/second-runtime)"
    exec psql -XAt -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL' | grep -qx t
SELECT count(*) > 0 AND bool_and(organization='calendar-test'
    AND actor='bffffa2f-48e8-4113-9d7c-d0c24c34b64e' AND member IN ('46de3c9a-04d8-41ce-a54e-dde67e4dcbac', actor))
    AND NOT has_table_privilege('calendar_settings_diagnosis', 'UPDATE, DELETE')
    AND NOT has_table_privilege('calendar_settings_receipt', 'UPDATE, DELETE')
FROM calendar_settings_diagnosis;
SQL
echo "PASS Calendar diagnoses record only authorized members and the runtime cannot rewrite history"
# A second deployment for another organization, on the same database. The fixture reaches it under the certificate's name.
fixture two-deployments first
docker run -d --name "$project-second" --network "$network" \
    --read-only --cap-drop ALL --security-opt no-new-privileges -v "$root/client:/run/fp/workload:ro" \
    -v "$root/client/application-second.json:/run/fp/workload/application.json:ro" \
    -v "$root/client:/fixture:ro" "$CALENDAR_IMAGE" >/dev/null
target=(--add-host "client:$(docker inspect --format "{{(index .NetworkSettings.Networks \"$network\").IPAddress}}" "$project-second")")
fixture two-deployments second || { docker logs "$project-second"; exit 1; }
target=()
fixture two-deployments after
docker rm -f "$project-second" >/dev/null
docker restart "$project-api" >/dev/null
fixture after-restart
if [[ -n "${CALENDAR_UPGRADE_IMAGE:-}" ]]; then
    fixture legacy-event
fi
docker start "$project-audit" >/dev/null
for _ in $(seq 1 20); do
    if compose exec -T postgres sh -ec 'export PGUSER=fp_audit_runtime PGPASSWORD="$(cat /fixture/third-runtime)"
        exec psql -XAt -v ON_ERROR_STOP=1 -d fp_audit' <<'SQL' | grep -qx 2
SELECT count(*) FROM audit_record
WHERE organization = 'calendar-test'
AND payload->>'actorId' = 'bffffa2f-48e8-4113-9d7c-d0c24c34b64e'
AND payload->>'action' IN ('org.fuzzypeanut.calendar.event.create', 'org.fuzzypeanut.calendar.event.update')
AND payload::text NOT LIKE '%Private%' AND payload::text NOT LIKE '%Confidential%';
SQL
    then
        echo 'PASS real platform Audit delivery after outage and restart, with actor attribution and metadata only'
        fixture booking exercise
        # Hold an uncommitted closure across the read. The returned ID is the
        # synchronization point, so this does not depend on a timing delay.
        coproc closure {
            compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_r PGPASSWORD="$(cat /fixture/second-runtime)"
                exec psql -XqAt -v ON_ERROR_STOP=1 -d fp_calendar'
        }
        writer=$closure_PID
        printf "%s\n" "BEGIN;" "UPDATE calendar_resources SET open=false WHERE organization_id='calendar-test' AND name='Private room' AND open RETURNING id;" >&"${closure[1]}"
        read -r -t 15 room <&"${closure[0]}"
        fixture booking reading "$room"
        printf 'ROLLBACK;\n\\q\n' >&"${closure[1]}"
        wait "$writer"
        if [[ "${CALENDAR_INCREMENT_TWO:-0}" == 1 ]]; then
            fixture increment-two
            if [[ "${CALENDAR_GROUP_TEST:-0}" == 1 ]]; then
                fixture group-sharing
                source tests/groups.sh
                if [[ "${CALENDAR_DAV_TEST:-0}" == 1 ]]; then fixture caldav-group-write; fi
                command_as_migrator authorization "$authorization" install-policy calendar-test calendar-test 1 /fixture/policy-withdrawn
                fixture group-withdrawn
                fixture booking withdrawn
                if [[ "${CALENDAR_DAV_TEST:-0}" == 1 ]]; then fixture caldav-group-withdrawn; fi
            fi
        fi
        if [[ "${CALENDAR_INCREMENT_THREE:-0}" == 1 ]]; then
            fixture collaboration-create
            docker restart "$project-api" >/dev/null
            fixture collaboration-after-restart
            replies=0
            for _ in $(seq 1 20); do
                replies=$(compose exec -T postgres sh -ec 'export PGUSER=fp_audit_runtime PGPASSWORD="$(cat /fixture/third-runtime)"
                    exec psql -XAt -v ON_ERROR_STOP=1 -d fp_audit' <<'SQL'
SELECT count(*) FROM audit_record
WHERE organization='calendar-test' AND payload->>'action'='org.fuzzypeanut.calendar.event.invitation.update'
AND payload->>'actorId'='46de3c9a-04d8-41ce-a54e-dde67e4dcbac'
AND payload::text NOT LIKE '%example.test%';
SQL
)
                if [[ "$replies" == 3 ]]; then break; fi
                sleep 1
            done
            [[ "$replies" == 3 ]]
            echo 'PASS three actor-attributed RSVP Audit records without attendee addresses'
        fi
        if [[ "${CALENDAR_LIMIT_TEST:-0}" == 1 ]]; then source tests/limits.sh; source tests/audited.sh; source tests/connections.sh; fi
        if [[ "${CALENDAR_MAIL_TEST:-0}" == 1 ]]; then fixture mail-scheduling; fi
        if [[ "${CALENDAR_MEASURE:-0}" == 1 ]]; then
            compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
                psql -X -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL'
INSERT INTO calendar_events (organization_id, owner_id, id, details, all_day)
SELECT 'calendar-test', 'bffffa2f-48e8-4113-9d7c-d0c24c34b64e', gen_random_uuid(),
    jsonb_build_object('title', 'Load fixture ' || item, 'description', '', 'location', '',
        'when', jsonb_build_object('kind', 'allDay', 'start', day, 'end', day + 1)),
    daterange(day, day + 1)
FROM generate_series(1, 6600) item
CROSS JOIN LATERAL (SELECT date '2026-12-07' + (item - 1) / 50 + CASE WHEN item > 300 THEN 1 ELSE 0 END AS day) AS start_date;
ANALYZE calendar_events;
SQL
            if [[ "${CALENDAR_RECURRING_LOAD:-0}" == 1 ]]; then
                compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
                    psql -X -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL'
INSERT INTO calendar_events (organization_id,owner_id,id,details,all_day)
SELECT 'calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e',gen_random_uuid(),
    jsonb_build_object('title','Recurring fixture ' || item,'description','','location','',
        'when',jsonb_build_object('kind','allDay','start','2026-01-05','end','2026-01-06'),
        'repeat',jsonb_build_object('frequency',CASE WHEN item <= 20 THEN 'daily' ELSE 'weekly' END,
            'interval',1,'end',jsonb_build_object('kind','never'))),
    daterange('2026-01-05','2026-01-06')
FROM generate_series(1,60) AS item;
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date)
SELECT organization_id,owner_id,id,'2026-12-07' FROM calendar_events
WHERE details ? 'repeat' ORDER BY id LIMIT 10;
ANALYZE calendar_events;
SQL
                fixture measure-recurrence
            else
                fixture measure
            fi
            docker stats --no-stream --format '{{.Name}} memory {{.MemUsage}} CPU {{.CPUPerc}}' \
                "$project-api" "$project-authorization" "$project-audit" "$project-identity" "${project}-postgres-1"
        fi
        if [[ "${CALENDAR_INTERCHANGE_TEST:-0}" == 1 ]]; then
            fixture interchange
            docker restart "$project-api" >/dev/null
            fixture provider-replay
        fi
        if [[ "${CALENDAR_SUBSCRIPTION_TEST:-0}" == 1 ]]; then
            fixture subscriptions
            source tests/subscription-access.sh
        fi
        if [[ "${CALENDAR_LIMIT_TEST:-0}" == 1 ]]; then source tests/capacity.sh; fi
        if [[ "${CALENDAR_DAV_TEST:-0}" == 1 ]]; then
            fixture caldav
            fixture caldav-shared
            delivered=0
            for _ in $(seq 1 20); do
                delivered=$(compose exec -T postgres sh -ec 'export PGUSER=fp_audit_runtime PGPASSWORD="$(cat /fixture/third-runtime)"
                    exec psql -XAt -v ON_ERROR_STOP=1 -v target="$(cat /fixture/caldav-shared-event)" -d fp_audit' <<'SQL'
SELECT count(DISTINCT payload->>'action') FROM audit_record
WHERE organization='calendar-test' AND payload->>'target'=:'target'
AND payload->>'actorId'='46de3c9a-04d8-41ce-a54e-dde67e4dcbac'
AND payload->>'action' IN ('org.fuzzypeanut.calendar.event.create','org.fuzzypeanut.calendar.event.update',
    'org.fuzzypeanut.calendar.event.delete');
SQL
)
                if [[ "$delivered" == 3 ]]; then break; fi
                sleep 1
            done
            [[ "$delivered" == 3 ]]
            echo 'PASS platform Audit attributes shared-calendar CalDAV create, update and delete to the editor'
            # As many events as one answer may hold, each with the longest description.
            compose exec -T postgres sh -ec 'export PGUSER=fp_calendar_m PGPASSWORD="$(cat /fixture/second-migration)"
                exec psql -Xq -v ON_ERROR_STOP=1 -d fp_calendar' <<'SQL'
INSERT INTO calendars (organization_id,owner_id,id,name,color)
VALUES ('calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000beef','Hostile fixture','#23716c');
INSERT INTO calendar_events (organization_id,owner_id,calendar_id,id,details,all_day)
SELECT 'calendar-test','bffffa2f-48e8-4113-9d7c-d0c24c34b64e','00000000-0000-4000-8000-00000000beef',gen_random_uuid(),
    jsonb_build_object('title','Hostile fixture ' || item,'description',repeat('x',8192),'location','',
        'calendarId','00000000-0000-4000-8000-00000000beef',
        'when',jsonb_build_object('kind','allDay','start','2026-12-08','end','2026-12-09')),
    daterange('2026-12-08','2026-12-09')
FROM generate_series(1,2000) AS item;
SQL
            hostile=0
            fixture hostile || hostile=$?
            docker stats --no-stream --format 'MEASURED memory after the hostile requests: {{.MemUsage}}' "$project-api"
            alive=$(docker inspect "$project-api" --format '{{.State.Running}} {{.State.OOMKilled}} {{.RestartCount}}')
            [[ "$hostile" == 0 && "$alive" == 'true false 0' ]] || {
                echo "FAIL hostile requests: exit $hostile; Calendar running, out of memory, restarts: $alive"; exit 1; }
            echo 'PASS Calendar stays within its 128 MiB under hostile requests'
        fi
        booking_audited=0
        for _ in $(seq 1 20); do
            booking_audited=$(compose exec -T postgres sh -ec 'export PGUSER=fp_audit_runtime PGPASSWORD="$(cat /fixture/third-runtime)"
                exec psql -XAt -v ON_ERROR_STOP=1 -v target="$(cat /fixture/booking-id)" -d fp_audit' <<'SQL'
SELECT count(*) FROM audit_record
WHERE organization='calendar-test' AND payload->>'target'=:'target'
AND payload->>'actorId'='bffffa2f-48e8-4113-9d7c-d0c24c34b64e'
AND payload->>'action' IN ('org.fuzzypeanut.calendar.booking.create','org.fuzzypeanut.calendar.booking.update',
    'org.fuzzypeanut.calendar.booking.delete')
AND payload::text NOT LIKE '%Private room%' AND NOT (payload ?| ARRAY['schedule','start','name','resourceId']);
SQL
)
            if [[ "$booking_audited" == 3 ]]; then break; fi
            sleep 1
        done
        [[ "$booking_audited" == 3 ]]
        echo 'PASS one metadata-only booking Audit entry per committed create, reschedule and cancellation'
        exit 0
    fi
    sleep 1
done
docker logs "$project-api"
docker logs "$project-audit"
exit 1
