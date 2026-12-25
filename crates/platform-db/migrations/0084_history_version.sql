-- The version of the record each change made (ADR 0055 section 8), so that
-- what changed since a version is asked without comparing times. Entries
-- written before have none. The grants and the row-level security of the
-- table cover the column.
ALTER TABLE record_history ADD COLUMN version bigint;
