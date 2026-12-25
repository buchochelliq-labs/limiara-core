-- What each write changed that no history entry tells (ADR 0055 section 8),
-- by field name, so that a signature never looks untouched because history
-- was off. Entries that do not know have none. The grants and the row-level
-- security of the table cover the column.
ALTER TABLE record_activity ADD COLUMN unrecorded text[];
