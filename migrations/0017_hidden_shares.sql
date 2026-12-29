-- A member may leave a calendar that somebody shared with them out of their own views. The share itself stays with
-- its owner. The entry goes with the calendar, and it applies again if the calendar is shared again.
CREATE TABLE calendar_hidden_shares (
    organization_id text NOT NULL,
    member_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    calendar_id uuid NOT NULL,
    PRIMARY KEY (organization_id, member_id, calendar_id),
    FOREIGN KEY (organization_id, owner_id, calendar_id) REFERENCES calendars ON DELETE CASCADE
);

CREATE INDEX calendar_hidden_shares_calendar ON calendar_hidden_shares (organization_id, owner_id, calendar_id);
