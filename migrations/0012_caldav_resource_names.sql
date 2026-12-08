ALTER TABLE calendar_events ADD COLUMN dav_name text
    CHECK (dav_name IS NULL OR dav_name ~ '^[-a-zA-Z0-9._~]{1,180}[.]ics$');
CREATE UNIQUE INDEX calendar_dav_resource_name
    ON calendar_events (organization_id, owner_id, calendar_id, dav_name) NULLS NOT DISTINCT
    WHERE dav_name IS NOT NULL;
