-- Who deleted each record in the recycle bin, and the indexes the bin of
-- the whole workspace is listed by (ADR 0056 §3).
--
-- `updated_by` is the deleter only until a system edit in the bin replaces
-- it, so the deleter has a column of its own: set by a delete and its
-- cascade, cleared by a restore. No history or change-log row is written
-- for it.
ALTER TABLE records ADD COLUMN deleted_by uuid;

-- Records already in the bin are filled only from the entry of the deletion
-- they are there by, never from an earlier one that was undone: the entry
-- is written after the record is stamped, so it is no older than
-- `deleted_at`. History has it where the object tracks history.
UPDATE records r
SET deleted_by = e.changed_by
FROM (
    SELECT DISTINCT ON (h.tenant_id, h.record_id)
           h.tenant_id, h.record_id, h.changed_by
    FROM record_history h
    JOIN records b ON b.tenant_id = h.tenant_id AND b.id = h.record_id
    WHERE h.kind = 'deleted' AND b.deleted_at IS NOT NULL
      AND h.changed_at >= b.deleted_at
    ORDER BY h.tenant_id, h.record_id, h.changed_at DESC, h.id DESC
) e
WHERE r.tenant_id = e.tenant_id AND r.id = e.record_id
  AND e.changed_by IS NOT NULL;

-- Otherwise the audit log, read once. A record with neither keeps no name.
UPDATE records r
SET deleted_by = e.actor_id
FROM (
    SELECT DISTINCT ON (a.tenant_id, a.target)
           a.tenant_id, a.target, a.actor_id, a.occurred_at
    FROM audit_log a
    WHERE a.action = 'records.record.deleted'
    ORDER BY a.tenant_id, a.target, a.occurred_at DESC, a.id DESC
) e
WHERE r.tenant_id = e.tenant_id AND e.target = 'record:' || r.public_id
  AND r.deleted_at IS NOT NULL AND r.deleted_by IS NULL
  AND e.occurred_at >= r.deleted_at AND e.actor_id IS NOT NULL;

-- The bin by owner: what a member sees of records private to their owners
-- is found from the owner, whatever the size of the bin.
CREATE INDEX records_bin_owner_idx ON records (tenant_id, owner_id, object_id)
    WHERE deleted_at IS NOT NULL;
-- The bin by deleter, for "Deleted by me".
CREATE INDEX records_bin_deleter_idx ON records (tenant_id, deleted_by, deleted_at, id)
    WHERE deleted_at IS NOT NULL;
-- The bin by name, of the workspace and of one object. By deletion time
-- both exist: records_tenant_bin_idx and records_tenant_deleted_idx.
CREATE INDEX records_bin_name_idx ON records (tenant_id, name_key, id)
    WHERE deleted_at IS NOT NULL;
CREATE INDEX records_bin_object_name_idx ON records (tenant_id, object_id, name_key, id)
    WHERE deleted_at IS NOT NULL;
