-- Read-only fields (ADR 0035 slice 3): a field whose values are shown but
-- never changed by any member, administrators included. Contacts' disabled
-- and archived custom fields move to the engine as read-only fields.
ALTER TABLE field_definitions ADD COLUMN read_only boolean NOT NULL DEFAULT false;
