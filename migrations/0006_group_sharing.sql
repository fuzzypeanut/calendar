CREATE TABLE calendar_group_grants (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    calendar_id uuid NOT NULL,
    group_id text NOT NULL CHECK (length(group_id) BETWEEN 1 AND 128),
    access smallint NOT NULL CHECK (access BETWEEN 1 AND 5),
    PRIMARY KEY (organization_id, owner_id, calendar_id, group_id),
    FOREIGN KEY (organization_id, owner_id, calendar_id) REFERENCES calendars ON DELETE CASCADE
);

CREATE INDEX calendar_group_grants_group ON calendar_group_grants (organization_id, group_id);
