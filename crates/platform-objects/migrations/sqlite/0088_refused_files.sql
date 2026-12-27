-- The images that could not be saved, until the member hides the notice of
-- each (ADR 0055 section 7): which, for which record and field, when and why.
-- Ids and a code only, never anything of the image or of the record.
CREATE TABLE refused_files (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  -- When it was taken, or signed.
  at TEXT NOT NULL,
  code TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
-- A record's, for its purge.
CREATE INDEX refused_files_record_idx ON refused_files (tenant_id, record_id);
-- The last ones, which are kept.
CREATE INDEX refused_files_at_idx ON refused_files (tenant_id, at, id);
