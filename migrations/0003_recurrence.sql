ALTER TABLE calendar_events ADD COLUMN recurrence_cutoff date;

CREATE INDEX calendar_event_series ON calendar_events (organization_id, owner_id)
    WHERE details ? 'repeat';

CREATE TABLE calendar_event_overrides (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    event_id uuid NOT NULL,
    occurrence_date date NOT NULL,
    details jsonb,
    timed tstzrange,
    all_day daterange,
    PRIMARY KEY (organization_id, owner_id, event_id, occurrence_date),
    FOREIGN KEY (organization_id, owner_id, event_id)
        REFERENCES calendar_events ON DELETE CASCADE,
    CHECK ((details IS NULL AND num_nonnulls(timed, all_day) = 0)
        OR (details IS NOT NULL AND num_nonnulls(timed, all_day) = 1))
);
