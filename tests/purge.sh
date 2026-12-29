#!/usr/bin/env bash
# Retained-data purge (maintenance/purge.sql). PostgreSQL only; no services.
#   bash tests/purge.sh
# Purges one of two organizations from every table that holds an organization, keeps the other one and the server's
# own policy, and refuses to start when a table is missing from the purge's lists.
set -euo pipefail
cd "$(dirname "$0")/.."
postgres=postgres@sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328
name="fp-calendar-purge-$(date +%s)-$$"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT
docker run -d --name "$name" --memory 512m --memory-swap 512m --network none -e POSTGRES_PASSWORD=test "$postgres" -c fsync=off >/dev/null
psql() { docker exec -i -e PGPASSWORD=test "$name" psql -X -q -v ON_ERROR_STOP=1 -h 127.0.0.1 -U postgres "$@"; }
for _ in $(seq 1 180); do psql -c 'SELECT 1' >/dev/null 2>&1 && break; sleep 0.5; done
fail() { echo "FAIL $1" >&2; exit 1; }
psql -c 'CREATE ROLE calendar_r' -c 'CREATE DATABASE calendar'
for f in migrations/*.sql; do psql -d calendar < "$f"; done
psql -d calendar < maintenance/purge.sql

for org in org-a org-b; do psql -d calendar -v org="$org" <<'SQL'
\set one 11111111-1111-4111-8111-111111111111
\set two 22222222-2222-4222-8222-222222222222
INSERT INTO calendars (organization_id,owner_id,id,name,color) VALUES (:'org',:'one',:'one','Work','#23716c');
INSERT INTO calendar_grants (organization_id,owner_id,calendar_id,grantee_id,access) VALUES (:'org',:'one',:'one',:'two',3);
INSERT INTO calendar_group_grants (organization_id,owner_id,calendar_id,group_id,access) VALUES (:'org',:'one',:'one','team',3);
INSERT INTO calendar_hidden_shares (organization_id,member_id,owner_id,calendar_id) VALUES (:'org',:'two',:'one',:'one');
INSERT INTO calendar_subscriptions (organization_id,owner_id,calendar_id,source,interval_minutes) VALUES (:'org',:'one',:'one','https://calendar.example.test',60);
INSERT INTO calendar_events (organization_id,owner_id,id,calendar_id,details,all_day) VALUES (:'org',:'one',:'one',:'one','{}','[2026-12-08,2026-12-09)');
INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date) VALUES (:'org',:'one',:'one','2026-12-08');
INSERT INTO calendar_event_changes (organization_id,owner_id,request_id,request_digest,event_id,revision,operation) VALUES (:'org',:'one',:'one','',:'one',1,'create');
INSERT INTO calendar_invitation_responses (organization_id,owner_id,event_id,attendee_id,event_revision,response) VALUES (:'org',:'one',:'one',:'two',1,'accepted');
INSERT INTO calendar_mail_organizers (organization_id,owner_id,event_id,account_id,address) VALUES (:'org',:'one',:'one',:'one','one@example.test');
INSERT INTO calendar_mail_operations (operation_id,organization_id,owner_id,event_id,sequence,recipient,method,request,stamped_at) VALUES (gen_random_uuid(),:'org',:'one',:'one',1,'two@example.test','REQUEST','{}',now());
INSERT INTO calendar_email_responses (organization_id,owner_id,event_id,attendee,occurrence,sequence,stamped_at,response) VALUES (:'org',:'one',:'one','two@example.test','',1,now(),'accepted');
INSERT INTO calendar_mail_cursors (organization_id,owner_id) VALUES (:'org',:'one');
INSERT INTO calendar_scheduling_preferences (organization_id,actor_id,work_start,work_end) VALUES (:'org',:'one',540,1020);
INSERT INTO calendar_ical_import_requests (organization_id,owner_id,request_id,digest,applied) VALUES (:'org',:'one',:'one','',1);
INSERT INTO calendar_resources (organization_id,id,name,kind,open,max_minutes,advance_days,max_occurrences) VALUES (:'org',:'one','Room','room',true,60,30,1);
INSERT INTO calendar_bookings (organization_id,resource_id,id,actor_id,schedule) VALUES (:'org',:'one',:'one',:'one','{}');
INSERT INTO calendar_booking_slots (organization_id,resource_id,booking_id,starts_at,ends_at) VALUES (:'org',:'one',:'one','2026-12-08 09:00Z','2026-12-08 10:00Z');
INSERT INTO calendar_hours_policy (scope,revision,locked) VALUES (:'org',1,false);
INSERT INTO calendar_settings_receipt (level,scope,actor,request_id,changes,snapshot) VALUES ('organization',:'org',:'one',:'one','{}','{}');
INSERT INTO calendar_settings_diagnosis (organization,actor,member) VALUES (:'org',:'one',:'two');
INSERT INTO fp_retained.calendar_scope (organization,scope_id) VALUES (:'org','scope-' || :'org');
INSERT INTO fp_retained.calendar_purge_grant (plan_hash,organization,scope_id) VALUES (rpad(:'org',43,'A'),:'org','scope-' || :'org');
SQL
done
purge() { psql -t -A -d calendar -c "SELECT fp_retained.purge(rpad('$1',43,'A'),'$1','$2','scope-$1')" 2>&1; }
refused() { # refused ORGANIZATION PLUGIN MESSAGE
    if answer=$(purge "$1" "$2"); then fail "the purge ran although it had to say: $3"; fi
    grep -q "$3" <<<"$answer" || fail "wrong error: $answer"
}
# rows ORGANIZATION: the tables that hold an organization, each with the number of its rows. The tables come from
# the schema and not from the purge, so a new table without a row above fails the check as well.
rows() {
    psql -t -A -d calendar <<SQL
SELECT table_name || ' ' || (xpath('/row/n/text()',query_to_xml(format('SELECT count(*) AS n FROM public.%I WHERE %I=%L',table_name,column_name,'$1'),false,true,'')))[1]
FROM information_schema.columns WHERE table_schema='public' AND column_name IN ('organization_id','organization','scope') ORDER BY 1;
SQL
}
[[ "$(rows org-a | wc -l)" -ge 21 ]] || fail 'tables are missing from the check'
for org in org-a org-b; do if rows "$org" | grep ' 0$'; then fail "$org has no row in these tables: add one above"; fi; done

# A table that the purge does not know stops it before it deletes anything.
psql -d calendar -c 'CREATE TABLE surprise (organization_id text)'
refused org-a org.fuzzypeanut.calendar 'purge list is missing table surprise'
psql -d calendar -c 'DROP TABLE surprise'
refused org-a org.fuzzypeanut.contacts 'purge application denied'
psql -d calendar -c "INSERT INTO fp_retained.calendar_scope (organization,scope_id) VALUES ('','scope-')" \
    -c "INSERT INTO fp_retained.calendar_purge_grant (plan_hash,organization,scope_id) VALUES (rpad('',43,'A'),'','scope-')"
refused '' org.fuzzypeanut.calendar 'purge organization must not be empty'
if rows org-a | grep ' 0$'; then fail 'a refused purge deleted something'; fi
echo 'PASS an unknown table, another application and an empty organization stop the purge before any delete'

receipt=$(purge org-a org.fuzzypeanut.calendar)
[[ "$receipt" == fp.retained-purge.v1/deleted/org-a* ]] || fail "unexpected receipt: $receipt"
if rows org-a | grep -v ' 0$'; then fail 'rows of the purged organization remain in these tables'; fi
if rows org-b | grep ' 0$'; then fail 'rows of another organization are gone from these tables'; fi
[[ "$(psql -t -A -d calendar -c "SELECT count(*) FROM calendar_hours_policy WHERE scope=''")" == 1 ]] || fail "the server's own policy is gone"
[[ "$(purge org-a org.fuzzypeanut.calendar)" == "$receipt" ]] || fail 'the receipt cannot be read again'
echo 'PASS one organization is purged from every table while another one and the server policy remain'

# A new release updates the function in place, and the maintenance login keeps its right to call it.
psql -d calendar -c 'GRANT EXECUTE ON FUNCTION fp_retained.purge(text,text,text,text) TO calendar_r'
sed -n '/^CREATE OR REPLACE FUNCTION fp_retained.purge/,/^REVOKE ALL ON FUNCTION/p' maintenance/purge.sql | psql -d calendar
[[ "$(psql -t -A -d calendar -c "SELECT has_function_privilege('calendar_r','fp_retained.purge(text,text,text,text)','EXECUTE')")" == t ]] \
    || fail 'the update removed the right to call the purge'
echo 'PASS the purge function updates in place and keeps its grant'
