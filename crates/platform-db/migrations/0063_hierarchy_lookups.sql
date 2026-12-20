-- Hierarchy lookups (ADR 0045 E3): a lookup to its own object may form a
-- hierarchy, whose writes are checked for cycles and depth. Fixed once the
-- field exists. field_definitions is already tenant-scoped with forced RLS.
ALTER TABLE field_definitions
    ADD COLUMN hierarchy boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT field_definitions_hierarchy_shape_check CHECK (
        NOT hierarchy OR (field_type = 'lookup' AND reference_object_id = object_id));
