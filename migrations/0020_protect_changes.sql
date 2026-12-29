-- The service appends changes and marks their delivery. It cannot alter or delete what a change says.
DO $$
DECLARE
    runtime name;
BEGIN
    FOR runtime IN SELECT rolname FROM pg_roles WHERE rolname IN (current_database() || '_r', current_database() || '_runtime') LOOP
        EXECUTE format('REVOKE UPDATE, DELETE, TRUNCATE ON calendar_event_changes FROM %I', runtime);
        EXECUTE format('GRANT UPDATE (audit_delivered_at, audit_refused_at) ON calendar_event_changes TO %I', runtime);
    END LOOP;
END $$;
