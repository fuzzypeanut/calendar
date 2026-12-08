CREATE TABLE calendar_mail_organizers (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    event_id uuid NOT NULL,
    account_id uuid NOT NULL,
    address text NOT NULL,
    cancelled boolean NOT NULL DEFAULT false,
    PRIMARY KEY (organization_id, owner_id, event_id)
);

CREATE TABLE calendar_mail_operations (
    operation_id uuid PRIMARY KEY,
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    event_id uuid NOT NULL,
    sequence integer NOT NULL,
    recipient text NOT NULL,
    method text NOT NULL CHECK (method IN ('REQUEST','CANCEL')),
    request jsonb NOT NULL,
    stamped_at timestamptz NOT NULL,
    UNIQUE (organization_id, owner_id, event_id, sequence, recipient, method),
    FOREIGN KEY (organization_id,owner_id,event_id) REFERENCES calendar_mail_organizers
);

CREATE TABLE calendar_email_responses (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    event_id uuid NOT NULL,
    attendee text NOT NULL,
    occurrence text NOT NULL,
    sequence integer NOT NULL,
    stamped_at timestamptz NOT NULL,
    response text NOT NULL CHECK (response IN ('accepted','declined','tentative')),
    PRIMARY KEY (organization_id, owner_id, event_id, attendee, occurrence),
    FOREIGN KEY (organization_id,owner_id,event_id) REFERENCES calendar_mail_organizers
);

CREATE TABLE calendar_mail_cursors (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    position bigint NOT NULL DEFAULT 0 CHECK (position >= 0),
    PRIMARY KEY (organization_id,owner_id)
);

ALTER TABLE calendar_event_changes DROP CONSTRAINT calendar_event_changes_resource_kind_check;
ALTER TABLE calendar_event_changes ADD CONSTRAINT calendar_event_changes_resource_kind_check
    CHECK (resource_kind IN ('event','calendar','calendar.share','event.invitation','event.mail'));
