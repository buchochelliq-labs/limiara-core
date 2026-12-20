-- Auto-numbered record names (ADR 0045 E4): an object may have the engine
-- name each record with a prefix and the object's next number. The number
-- is counted apart from record_sequence, which records with device-made or
-- imported ids pass by. object_definitions is already tenant-scoped with
-- forced RLS.
ALTER TABLE object_definitions
    ADD COLUMN name_auto jsonb
        CHECK (name_auto IS NULL OR jsonb_typeof(name_auto) = 'object'),
    ADD COLUMN name_sequence bigint NOT NULL DEFAULT 0
        CHECK (name_sequence >= 0);
