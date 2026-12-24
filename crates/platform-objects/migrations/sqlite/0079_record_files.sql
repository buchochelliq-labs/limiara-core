-- The sealed files that records hold (ADR 0055 sections 2 and 5): each ties
-- one file, kept beside this workspace's database, to one record and one
-- field, and holds its key, its sizes and its hash. A row that has lost its
-- key is a marker of an erased file.
CREATE TABLE record_files (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  -- Never leaves this file except inside an encrypted backup of it.
  sealing_key BLOB CHECK (sealing_key IS NULL
    OR (typeof(sealing_key) = 'blob' AND length(sealing_key) = 32)),
  sha256 TEXT CHECK (sha256 IS NULL OR length(sha256) = 64),
  bytes INTEGER NOT NULL CHECK (bytes >= 0),
  -- The preview's size, if the file has one.
  preview_bytes INTEGER CHECK (preview_bytes IS NULL OR preview_bytes >= 0),
  added_at TEXT NOT NULL,
  -- When the record stopped holding it. It is kept for a while after.
  removed_at TEXT,
  -- What the file held is forgotten with its key.
  CHECK ((sealing_key IS NULL) = (sha256 IS NULL)),
  PRIMARY KEY (tenant_id, id)
);
-- A record's files, for its purge and its field.
CREATE INDEX record_files_record_idx ON record_files (tenant_id, record_id, field_id);
-- The files of a field that was deleted, with its object or alone.
CREATE INDEX record_files_field_idx ON record_files (tenant_id, field_id)
  WHERE sealing_key IS NOT NULL;
-- Files waiting to be erased.
CREATE INDEX record_files_removed_idx ON record_files (tenant_id, removed_at)
  WHERE removed_at IS NOT NULL AND sealing_key IS NOT NULL;
