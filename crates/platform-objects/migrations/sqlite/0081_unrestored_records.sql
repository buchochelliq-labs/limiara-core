-- A count of the records the member restored on a synced device that left it
-- before the restore was sent (ADR 0056 §5), with no content, for their
-- next notice.
ALTER TABLE replica_draft_notices ADD COLUMN unrestored INTEGER NOT NULL DEFAULT 0
  CHECK (unrestored >= 0);
