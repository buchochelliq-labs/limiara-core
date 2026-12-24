-- Who deleted each record in the recycle bin, and the indexes the bin of
-- the whole workspace is listed by (ADR 0056 §3). The deleter is set by a
-- delete and its cascade and cleared by a restore, since updated_by stops
-- naming them once a system edit reaches the record in the bin.
ALTER TABLE records ADD COLUMN deleted_by TEXT;
-- Records already in the bin are filled only from the entry of the deletion
-- they are there by, never from an earlier one that was undone. The entry is
-- written after the record is stamped, so it is no older than deleted_at.
UPDATE records SET deleted_by = (
  SELECT h.changed_by FROM record_history h
  WHERE h.tenant_id = records.tenant_id AND h.record_id = records.id
    AND h.kind = 'deleted' AND h.changed_at >= records.deleted_at
  ORDER BY h.changed_at DESC, h.id DESC LIMIT 1)
WHERE deleted_at IS NOT NULL;
-- Otherwise the audit log, read once. A record with neither keeps no name.
UPDATE records SET deleted_by = e.actor_id
FROM (
  SELECT a.tenant_id, substr(a.target, 8) AS public_id, a.actor_id,
    max(a.occurred_at) AS occurred_at
  FROM audit_log a
  WHERE a.action = 'records.record.deleted' AND a.target LIKE 'record:%'
  GROUP BY a.tenant_id, a.target) AS e
WHERE records.tenant_id = e.tenant_id AND records.public_id = e.public_id
  AND records.deleted_at IS NOT NULL AND records.deleted_by IS NULL
  AND e.occurred_at >= records.deleted_at;
-- The bin by owner, which is how a member's own deleted records are found.
CREATE INDEX records_bin_owner_idx ON records (tenant_id, owner_id, object_id)
  WHERE deleted_at IS NOT NULL;
-- The bin by deleter.
CREATE INDEX records_bin_deleter_idx ON records (tenant_id, deleted_by, deleted_at, id)
  WHERE deleted_at IS NOT NULL;
-- The bin by name, of the workspace and of one object.
CREATE INDEX records_bin_name_idx ON records (tenant_id, name_key, id)
  WHERE deleted_at IS NOT NULL;
CREATE INDEX records_bin_object_name_idx ON records (tenant_id, object_id, name_key, id)
  WHERE deleted_at IS NOT NULL;
-- One object's bin by deletion time. The workspace's is records_tenant_bin_idx.
CREATE INDEX records_bin_object_idx ON records (tenant_id, object_id, deleted_at, id)
  WHERE deleted_at IS NOT NULL;
