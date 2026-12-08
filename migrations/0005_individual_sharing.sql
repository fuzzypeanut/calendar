ALTER TABLE calendars ADD UNIQUE (organization_id, id);

CREATE TABLE calendar_grants (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    calendar_id uuid NOT NULL,
    grantee_id uuid NOT NULL,
    access smallint NOT NULL CHECK (access BETWEEN 1 AND 5),
    PRIMARY KEY (organization_id, owner_id, calendar_id, grantee_id),
    FOREIGN KEY (organization_id, owner_id, calendar_id) REFERENCES calendars ON DELETE CASCADE,
    CHECK (owner_id <> grantee_id)
);

CREATE INDEX calendar_grants_recipient ON calendar_grants (organization_id, grantee_id);

CREATE UNIQUE INDEX calendar_event_org_id ON calendar_events (organization_id, id);

ALTER TABLE calendars ADD COLUMN share_revision bigint NOT NULL DEFAULT 0;

ALTER TABLE calendar_event_changes ADD COLUMN resource_kind text NOT NULL DEFAULT 'event'
    CHECK (resource_kind IN ('event', 'calendar', 'calendar.share'));
