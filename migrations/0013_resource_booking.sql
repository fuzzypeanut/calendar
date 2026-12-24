-- A resource belongs to an organization, never to a login or a shared calendar.
CREATE TABLE calendar_resources (
    organization_id text NOT NULL,
    id uuid NOT NULL,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    kind text NOT NULL CHECK (kind IN ('room', 'equipment')),
    open boolean NOT NULL,
    max_minutes smallint NOT NULL CHECK (max_minutes BETWEEN 1 AND 1440),
    advance_days smallint NOT NULL CHECK (advance_days BETWEEN 1 AND 366),
    max_occurrences smallint NOT NULL CHECK (max_occurrences BETWEEN 1 AND 52),
    PRIMARY KEY (organization_id, id)
);

CREATE UNIQUE INDEX calendar_resource_names ON calendar_resources (organization_id, lower(name));

CREATE TABLE calendar_bookings (
    organization_id text NOT NULL,
    resource_id uuid NOT NULL,
    id uuid NOT NULL,
    actor_id uuid NOT NULL,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    schedule jsonb NOT NULL,
    cancelled_at timestamptz,
    PRIMARY KEY (organization_id, resource_id, id),
    FOREIGN KEY (organization_id, resource_id) REFERENCES calendar_resources
);

CREATE INDEX calendar_bookings_by_actor ON calendar_bookings (organization_id, actor_id);

-- One locked resource row serializes overlap checks and policy changes. Slots for
-- a series are inserted together. Cancellation preserves already elapsed use.
CREATE TABLE calendar_booking_slots (
    organization_id text NOT NULL,
    resource_id uuid NOT NULL,
    booking_id uuid NOT NULL,
    starts_at timestamptz NOT NULL,
    ends_at timestamptz NOT NULL,
    CHECK (ends_at > starts_at AND ends_at <= starts_at + interval '24 hours'),
    PRIMARY KEY (organization_id, resource_id, starts_at),
    FOREIGN KEY (organization_id, resource_id, booking_id) REFERENCES calendar_bookings ON DELETE CASCADE
);

CREATE INDEX calendar_booking_slots_by_booking ON calendar_booking_slots (organization_id, resource_id, booking_id);

ALTER TABLE calendar_event_changes DROP CONSTRAINT calendar_event_changes_resource_kind_check;
ALTER TABLE calendar_event_changes ADD CONSTRAINT calendar_event_changes_resource_kind_check
    CHECK (resource_kind IN ('event', 'calendar', 'calendar.share', 'event.invitation', 'event.mail',
                             'calendar.subscription', 'resource', 'booking'));
