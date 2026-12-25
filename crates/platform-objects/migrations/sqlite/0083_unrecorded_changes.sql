-- What each write changed that no history entry tells (ADR 0055 section 8), as
-- a JSON list of field names, so that a signature never looks untouched
-- because history was off. Entries that do not know have none.
ALTER TABLE record_activity ADD COLUMN unrecorded TEXT;
