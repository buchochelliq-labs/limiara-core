-- A count of the member's unsent changes that went with a field that left
-- the device (ADR 0024, ADR 0036 §5.5), with no content, and whether the
-- fields a device retired before retiring removed their values have had
-- them removed since.
ALTER TABLE replica_draft_notices ADD COLUMN dropped INTEGER NOT NULL DEFAULT 0
  CHECK (dropped >= 0);
ALTER TABLE replica_sync ADD COLUMN retired_fields_scrubbed INTEGER NOT NULL DEFAULT 0
  CHECK (retired_fields_scrubbed IN (0, 1));
