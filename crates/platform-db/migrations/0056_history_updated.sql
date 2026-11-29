-- A history kind for a change recorded without its values (ADR 0035 §2):
-- Contacts' timeline kept that a record was updated, by whom and when, but
-- not what changed, and a migration brings those entries in as they are.
-- Like the lifecycle kinds, `updated` names no field; the CHECK pairing
-- `changed` with a field stays as it is. The table keeps its forced
-- row-level security, its policies and its append-only grants.
ALTER TABLE record_history DROP CONSTRAINT record_history_kind_check;
ALTER TABLE record_history ADD CONSTRAINT record_history_kind_check
    CHECK (kind IN ('created', 'changed', 'updated', 'deleted', 'undeleted', 'archived',
        'unarchived'));
