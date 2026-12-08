CREATE TABLE calendar_scheduling_preferences (
    organization_id text NOT NULL,
    actor_id uuid NOT NULL,
    work_start smallint NOT NULL CHECK (work_start BETWEEN 0 AND 1439),
    work_end smallint NOT NULL CHECK (work_end BETWEEN 0 AND 1439),
    show_time boolean NOT NULL,
    PRIMARY KEY (organization_id, actor_id),
    CHECK (work_start < work_end)
);
