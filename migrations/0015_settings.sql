-- A null choice inherits. Do not rewrite the member's pre-upgrade choices.
ALTER TABLE calendar_scheduling_preferences
    ALTER COLUMN show_time DROP NOT NULL,
    ADD COLUMN revision bigint NOT NULL DEFAULT 0 CHECK (revision BETWEEN 0 AND 9007199254740991);

-- The empty scope is the singleton server policy and serializes policy changes.
CREATE TABLE calendar_hours_policy (
    scope text PRIMARY KEY,
    revision bigint NOT NULL CHECK (revision BETWEEN 0 AND 9007199254740991),
    work_start smallint CHECK (work_start BETWEEN 0 AND 1438),
    work_end smallint CHECK (work_end BETWEEN 1 AND 1439),
    locked boolean NOT NULL,
    CHECK ((work_start IS NULL) = (work_end IS NULL) AND work_start < work_end),
    CHECK (NOT locked OR work_start IS NOT NULL)
);
INSERT INTO calendar_hours_policy (scope,revision,locked) VALUES ('',0,false);

CREATE TABLE calendar_settings_receipt (
    level text NOT NULL CHECK (level IN ('server','organization','personal')),
    scope text NOT NULL,
    actor uuid NOT NULL,
    request_id uuid NOT NULL,
    changes jsonb NOT NULL,
    snapshot jsonb NOT NULL,
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (level,scope,actor,request_id)
);
CREATE TABLE calendar_settings_diagnosis (
    organization text NOT NULL,
    actor uuid NOT NULL,
    member uuid NOT NULL,
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
DO $$
DECLARE
    runtime name;
BEGIN
    FOR runtime IN SELECT rolname FROM pg_roles WHERE rolname IN (current_database() || '_r', current_database() || '_runtime') LOOP
        EXECUTE format('REVOKE UPDATE, DELETE ON calendar_settings_receipt, calendar_settings_diagnosis FROM %I', runtime);
    END LOOP;
END $$;
