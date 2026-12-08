CREATE TABLE calendar_subscriptions (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    calendar_id uuid NOT NULL,
    source text NOT NULL CHECK (octet_length(source) BETWEEN 1 AND 2048),
    interval_minutes integer NOT NULL CHECK (interval_minutes BETWEEN 15 AND 10080),
    next_refresh timestamptz NOT NULL DEFAULT now(),
    refreshed_at timestamptz,
    last_error text CHECK (last_error IN ('destinationUnavailable', 'downloadFailed', 'unsupportedCalendar')),
    fence uuid,
    PRIMARY KEY (organization_id, owner_id, calendar_id),
    FOREIGN KEY (organization_id, owner_id, calendar_id) REFERENCES calendars ON DELETE CASCADE
);

CREATE INDEX calendar_subscriptions_due ON calendar_subscriptions (organization_id, next_refresh);

ALTER TABLE calendar_event_changes DROP CONSTRAINT calendar_event_changes_resource_kind_check;
ALTER TABLE calendar_event_changes ADD CONSTRAINT calendar_event_changes_resource_kind_check
    CHECK (resource_kind IN ('event','calendar','calendar.share','event.invitation','event.mail','calendar.subscription'));

CREATE INDEX calendar_event_changes_by_event ON calendar_event_changes (organization_id,event_id,changed_at DESC);
