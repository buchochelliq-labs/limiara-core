-- The standard Notes field every record has (ADR 0051 §4): long text kept
-- on the record itself, up to the platform's long-text limit, and the
-- object setting that turns it off. Turned off, notes are hidden and
-- cannot be written; what records hold is kept for when they are turned
-- on again.
ALTER TABLE records
    ADD COLUMN notes text
        CHECK (notes IS NULL OR char_length(notes) BETWEEN 1 AND 32768);

ALTER TABLE object_definitions
    ADD COLUMN notes_enabled boolean NOT NULL DEFAULT true;
