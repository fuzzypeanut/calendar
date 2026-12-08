ALTER TABLE calendar_event_changes
    ADD COLUMN audit_id uuid NOT NULL DEFAULT gen_random_uuid(),
    ADD COLUMN audit_delivered_at timestamptz;

CREATE INDEX calendar_event_changes_pending_audit
    ON calendar_event_changes (organization_id, changed_at, audit_id)
    WHERE audit_delivered_at IS NULL;
