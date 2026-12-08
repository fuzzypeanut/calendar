CREATE TABLE calendar_invitation_responses (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    event_id uuid NOT NULL,
    attendee_id uuid NOT NULL,
    event_revision bigint NOT NULL CHECK (event_revision > 0),
    response text NOT NULL CHECK (response IN ('accepted', 'declined', 'tentative')),
    PRIMARY KEY (organization_id, owner_id, event_id, attendee_id),
    FOREIGN KEY (organization_id, owner_id, event_id) REFERENCES calendar_events ON DELETE CASCADE
);

CREATE INDEX calendar_events_invitations ON calendar_events
    USING gin ((details -> 'attendees') jsonb_path_ops) WHERE details ? 'attendees';

ALTER TABLE calendar_event_changes DROP CONSTRAINT calendar_event_changes_resource_kind_check;
ALTER TABLE calendar_event_changes ADD CONSTRAINT calendar_event_changes_resource_kind_check
    CHECK (resource_kind IN ('event', 'calendar', 'calendar.share', 'event.invitation'));
