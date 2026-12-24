-- Who deleted each record in the recycle bin, and the indexes the bin of
-- the whole workspace is listed by (ADR 0056 §3).
--
-- `updated_by` is the deleter only until a system edit in the bin replaces
-- it, so the deleter has a column of its own: set by a delete and its
-- cascade, cleared by a restore. No history or change-log row is written
-- for it.
--
-- Records already in the bin are filled only from the entry of the deletion
-- they are there by, never from an earlier one that was undone: the entry
-- is written after the record is stamped, so it is no older than
-- `deleted_at`. History has it where the object tracks history, otherwise
-- the audit log, read once. A record with neither keeps no name.
--
-- ALTER TABLE stops everyone else's use of `records` until this migration
-- is committed, and an audit log can be long, so the names are worked out
-- before it.
CREATE TEMPORARY TABLE recycle_bin_deleters ON COMMIT DROP AS
SELECT DISTINCT ON (h.tenant_id, h.record_id)
       h.tenant_id, h.record_id, b.deleted_at, h.changed_by AS deleted_by
FROM record_history h
JOIN records b ON b.tenant_id = h.tenant_id AND b.id = h.record_id
WHERE h.kind = 'deleted' AND b.deleted_at IS NOT NULL
  AND h.changed_at >= b.deleted_at
ORDER BY h.tenant_id, h.record_id, h.changed_at DESC, h.id DESC;

DELETE FROM recycle_bin_deleters WHERE deleted_by IS NULL;

INSERT INTO recycle_bin_deleters (tenant_id, record_id, deleted_at, deleted_by)
SELECT b.tenant_id, b.id, b.deleted_at, e.actor_id
FROM (
    SELECT DISTINCT ON (a.tenant_id, a.target)
           a.tenant_id, a.target, a.actor_id, a.occurred_at
    FROM audit_log a
    WHERE a.action = 'records.record.deleted'
    ORDER BY a.tenant_id, a.target, a.occurred_at DESC, a.id DESC
) e
JOIN records b ON b.tenant_id = e.tenant_id
             AND 'record:' || b.public_id = e.target
WHERE b.deleted_at IS NOT NULL
  AND e.occurred_at >= b.deleted_at AND e.actor_id IS NOT NULL
  AND NOT EXISTS (
      SELECT 1 FROM recycle_bin_deleters d
      WHERE d.tenant_id = b.tenant_id AND d.record_id = b.id
  );

ALTER TABLE records ADD COLUMN deleted_by uuid;

-- A record restored since then, or deleted again, is there by another
-- deletion or none, and keeps no name.
UPDATE records r
SET deleted_by = d.deleted_by
FROM recycle_bin_deleters d
WHERE r.tenant_id = d.tenant_id AND r.id = d.record_id
  AND r.deleted_at = d.deleted_at;

DROP TABLE recycle_bin_deleters;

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
