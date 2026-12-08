CREATE TABLE calendars (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    id uuid NOT NULL,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    color text NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    PRIMARY KEY (organization_id, owner_id, id)
);

ALTER TABLE calendar_events ADD COLUMN calendar_id uuid,
    ADD FOREIGN KEY (organization_id, owner_id, calendar_id)
        REFERENCES calendars (organization_id, owner_id, id);

CREATE INDEX calendar_events_calendar ON calendar_events (organization_id, owner_id, calendar_id);
