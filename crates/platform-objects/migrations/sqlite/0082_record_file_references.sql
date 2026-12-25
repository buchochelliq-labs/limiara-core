-- What the two field types that hold files need (ADR 0055 sections 5 and 8).
-- The reference a record held to a file it no longer holds, so that the
-- member can see the file and put it back while it waits to be erased. It is
-- forgotten with the file's key.
ALTER TABLE record_files ADD COLUMN reference TEXT
  CHECK (reference IS NULL OR (removed_at IS NOT NULL AND sealing_key IS NOT NULL));
-- The version of the record each change made, so that what changed since a
-- version is asked without comparing times. Entries written before have none.
ALTER TABLE record_history ADD COLUMN version INTEGER;
