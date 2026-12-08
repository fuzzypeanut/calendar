ALTER TABLE calendar_events ADD COLUMN ical_uid text
    CHECK (ical_uid IS NULL OR octet_length(ical_uid) BETWEEN 1 AND 255),
    ADD COLUMN ical_timezones jsonb NOT NULL DEFAULT '{}'::jsonb;

CREATE UNIQUE INDEX calendar_external_uid
    ON calendar_events (organization_id, owner_id, calendar_id, ical_uid) NULLS NOT DISTINCT
    WHERE ical_uid IS NOT NULL;

CREATE TABLE calendar_ical_import_requests (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    request_id uuid NOT NULL,
    digest bytea NOT NULL,
    applied integer NOT NULL CHECK (applied BETWEEN 0 AND 500),
    PRIMARY KEY (organization_id, owner_id, request_id)
);
