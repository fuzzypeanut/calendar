CREATE TABLE calendar_events (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    id uuid NOT NULL,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    details jsonb NOT NULL,
    timed tstzrange,
    all_day daterange,
    PRIMARY KEY (organization_id, owner_id, id),
    CHECK (num_nonnulls(timed, all_day) = 1),
    CHECK (NOT isempty(timed) AND NOT lower_inf(timed) AND NOT upper_inf(timed)),
    CHECK (NOT isempty(all_day) AND NOT lower_inf(all_day) AND NOT upper_inf(all_day))
);

CREATE INDEX calendar_events_timed ON calendar_events USING gist (timed) WHERE timed IS NOT NULL;
CREATE INDEX calendar_events_all_day ON calendar_events USING gist (all_day) WHERE all_day IS NOT NULL;

CREATE TABLE calendar_event_changes (
    organization_id text NOT NULL,
    owner_id uuid NOT NULL,
    request_id uuid NOT NULL,
    request_digest bytea NOT NULL,
    event_id uuid NOT NULL,
    revision bigint NOT NULL,
    operation text NOT NULL CHECK (operation IN ('create', 'update', 'delete')),
    changed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization_id, owner_id, request_id)
);
