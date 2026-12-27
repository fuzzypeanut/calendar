-- Keep the personal indicator independently of the working-hours override.
ALTER TABLE calendar_scheduling_preferences
    ALTER COLUMN work_start DROP NOT NULL,
    ALTER COLUMN work_end DROP NOT NULL,
    ADD CONSTRAINT calendar_hours_pair CHECK ((work_start IS NULL) = (work_end IS NULL));
