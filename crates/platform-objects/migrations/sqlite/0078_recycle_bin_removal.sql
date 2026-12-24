-- When a workspace kept only on this device starts removing what is in its
-- recycle bins for good (ADR 0055 section 5). No row, or no date, means
-- nothing is removed. A synced workspace keeps no row, since its server
-- removes records.
CREATE TABLE recycle_bin_removal (
  tenant_id TEXT NOT NULL PRIMARY KEY,
  -- The latest time seen on the device's clock, to notice a jump.
  seen_at TEXT NOT NULL,
  -- Nothing is removed before it.
  removes_from TEXT,
  -- Whether the notice was shown and not dismissed yet.
  notice_open INTEGER NOT NULL DEFAULT 0 CHECK (notice_open IN (0, 1))
);

-- Finds the masters of a record by the record. Its details were already
-- found by record_references_target_idx. The record comes before the
-- workspace, of which a file holds one: SQLite has no statistics here, and
-- given (tenant_id, record_id) it walks every reference of the workspace in
-- the order of record_id for reads that should look up a target and sort.
CREATE INDEX record_references_record_idx
  ON record_references (record_id, tenant_id, field_id, target_id);
