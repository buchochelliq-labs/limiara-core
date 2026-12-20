-- Fields shown for some values of a picklist (ADR 0045 E5): forms and
-- record pages show the field only while the record's value of a picklist
-- of the same object is one of the named values. Presentation only.
-- field_definitions is already tenant-scoped with forced RLS.
ALTER TABLE field_definitions
    ADD COLUMN shown_for jsonb
        CHECK (shown_for IS NULL OR jsonb_typeof(shown_for) = 'object');
