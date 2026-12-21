-- The fields that say when an object's records are scheduled (ADR 0041
-- §4), by API name: the date or date-time start lists offer Reschedule for,
-- and the optional end that moves with it.
ALTER TABLE object_definitions
    ADD COLUMN calendar_start text
        CHECK (calendar_start IS NULL OR length(calendar_start) BETWEEN 1 AND 255),
    ADD COLUMN calendar_end text
        CHECK (calendar_end IS NULL OR length(calendar_end) BETWEEN 1 AND 255),
    ADD CONSTRAINT object_definitions_calendar_end_needs_start
        CHECK (calendar_end IS NULL OR calendar_start IS NOT NULL);
