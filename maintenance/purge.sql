-- Apply transactionally as Calendar's migration role. The shared data-owner
-- worker signs the Registry receipt only after this operation commits.
BEGIN;
CREATE SCHEMA fp_retained;
REVOKE ALL ON SCHEMA fp_retained FROM PUBLIC;

CREATE TABLE fp_retained.calendar_scope (
    organization text NOT NULL,
    scope_id text NOT NULL,
    held boolean NOT NULL DEFAULT false,
    retired_at timestamptz,
    PRIMARY KEY (organization, scope_id)
);
CREATE UNIQUE INDEX calendar_one_live_scope
    ON fp_retained.calendar_scope (organization) WHERE retired_at IS NULL;

CREATE TABLE fp_retained.calendar_purge_grant (
    plan_hash text PRIMARY KEY CHECK (plan_hash ~ '^[A-Za-z0-9_-]{43}$'),
    organization text NOT NULL,
    scope_id text NOT NULL,
    approved_by name NOT NULL DEFAULT session_user,
    approved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    completed_at timestamptz,
    completed_by name,
    FOREIGN KEY (organization, scope_id) REFERENCES fp_retained.calendar_scope
);
REVOKE ALL ON ALL TABLES IN SCHEMA fp_retained FROM PUBLIC;

CREATE OR REPLACE FUNCTION fp_retained.purge(plan text, org text, plugin text, scope text)
RETURNS text LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    approved fp_retained.calendar_purge_grant%ROWTYPE;
    target fp_retained.calendar_scope%ROWTYPE;
    item record;
    remains boolean;
    -- Every base table of the public schema is in exactly one of the two lists.
    -- A table in neither stops the purge before it deletes anything, so a later
    -- migration cannot be forgotten: its rows would otherwise remain while the
    -- receipt reports a complete deletion.
    --
    -- Each entry names a table and the column that holds the organization, in the
    -- order of deletion: a table comes before the one that it references. In
    -- "scope" columns the empty text is the server's own policy, which is kept.
    purged_tables constant text[] := ARRAY[
        ['calendar_mail_operations', 'organization_id'],
        ['calendar_email_responses', 'organization_id'],
        ['calendar_mail_organizers', 'organization_id'],
        ['calendar_mail_cursors', 'organization_id'],
        ['calendar_invitation_responses', 'organization_id'],
        ['calendar_event_overrides', 'organization_id'],
        ['calendar_events', 'organization_id'],
        ['calendar_event_changes', 'organization_id'],
        ['calendar_ical_import_requests', 'organization_id'],
        ['calendar_subscriptions', 'organization_id'],
        ['calendar_hidden_shares', 'organization_id'],
        ['calendar_grants', 'organization_id'],
        ['calendar_group_grants', 'organization_id'],
        ['calendars', 'organization_id'],
        ['calendar_booking_slots', 'organization_id'],
        ['calendar_bookings', 'organization_id'],
        ['calendar_resources', 'organization_id'],
        ['calendar_scheduling_preferences', 'organization_id'],
        ['calendar_settings_diagnosis', 'organization'],
        ['calendar_settings_receipt', 'scope'],
        ['calendar_hours_policy', 'scope']];
    -- Not any organization's data.
    kept_tables constant text[] := ARRAY['_sqlx_migrations'];
BEGIN
    IF plugin IS DISTINCT FROM 'org.fuzzypeanut.calendar' THEN
        RAISE EXCEPTION 'purge application denied';
    END IF;
    -- An empty organization would match the server's own policy.
    IF org = '' THEN
        RAISE EXCEPTION 'purge organization must not be empty';
    END IF;

    SELECT * INTO approved FROM fp_retained.calendar_purge_grant
        WHERE plan_hash = plan FOR UPDATE;
    IF NOT FOUND OR (approved.organization, approved.scope_id) IS DISTINCT FROM (org, scope) THEN
        RAISE EXCEPTION 'purge scope or owner authorization denied';
    END IF;

    SELECT * INTO STRICT target FROM fp_retained.calendar_scope
        WHERE organization = org AND scope_id = scope FOR UPDATE;
    IF approved.completed_at IS NOT NULL THEN
        -- A receipt lost after commit can be recovered without touching any
        -- data created under a later, independently authorized scope.
        RETURN 'fp.retained-purge.v1/deleted/' || plan;
    END IF;
    IF target.held OR target.retired_at IS NOT NULL THEN
        RAISE EXCEPTION 'scope held or already retired';
    END IF;

    -- Before deleting anything, every public base table must be accounted for.
    FOR item IN
        SELECT table_name AS name FROM information_schema.tables
        WHERE table_schema = 'public' AND table_type = 'BASE TABLE'
    LOOP
        IF NOT (item.name = ANY (purged_tables[:][1:1]) OR item.name = ANY (kept_tables)) THEN
            RAISE EXCEPTION 'purge list is missing table %', item.name;
        END IF;
    END LOOP;

    -- Registry withdrawal and fenced cleanup precede owner authorization.
    -- Fail and retry if another transaction is writing these tables. Hold
    -- the locks through commit so every Calendar table is consistent.
    FOR n IN 1 .. array_length(purged_tables, 1) LOOP
        EXECUTE format('LOCK TABLE public.%I IN SHARE ROW EXCLUSIVE MODE NOWAIT', purged_tables[n][1]);
    END LOOP;
    FOR n IN 1 .. array_length(purged_tables, 1) LOOP
        EXECUTE format('DELETE FROM public.%I WHERE %I = $1', purged_tables[n][1], purged_tables[n][2]) USING org;
    END LOOP;
    -- Nothing of the organization may remain in any purged table.
    FOR n IN 1 .. array_length(purged_tables, 1) LOOP
        EXECUTE format('SELECT EXISTS (SELECT 1 FROM public.%I WHERE %I = $1)', purged_tables[n][1], purged_tables[n][2])
            INTO remains USING org;
        IF remains THEN RAISE EXCEPTION 'purge did not remove the complete scope'; END IF;
    END LOOP;

    UPDATE fp_retained.calendar_scope SET retired_at = clock_timestamp()
        WHERE organization = org AND scope_id = scope;
    UPDATE fp_retained.calendar_purge_grant SET completed_at = clock_timestamp(), completed_by = session_user
        WHERE plan_hash = plan;
    RETURN 'fp.retained-purge.v1/deleted/' || plan;
END;
$$;
REVOKE ALL ON FUNCTION fp_retained.purge(text,text,text,text) FROM PUBLIC;
COMMIT;
