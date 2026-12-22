-- An update action may apply only its presets and ask for nothing, as a
-- one-press action such as a status change does; every other action still
-- asks for at least one field. A plugin's action may also always ask for a
-- second press before it runs (confirm), whatever fields it asks for.
-- quick_actions keeps its tenant_id, forced row-level security and
-- tenant-first indexes; only the check changes and the column is added.
ALTER TABLE quick_actions
    DROP CONSTRAINT quick_actions_fields_check,
    ADD CONSTRAINT quick_actions_fields_check CHECK (jsonb_typeof(fields) = 'array'
        AND jsonb_array_length(fields) BETWEEN 0 AND 20
        AND (jsonb_array_length(fields) >= 1
             OR (kind = 'update' AND presets <> '{}'::jsonb))),
    ADD COLUMN confirm boolean NOT NULL DEFAULT false;
