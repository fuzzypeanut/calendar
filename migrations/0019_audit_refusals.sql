-- A record that the platform's Audit refuses is kept here and tried again later, and the others do not wait for it.
ALTER TABLE calendar_event_changes ADD COLUMN audit_refused_at timestamptz;
