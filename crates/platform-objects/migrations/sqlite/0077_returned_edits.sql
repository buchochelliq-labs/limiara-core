-- A count of the records whose unsent changes were handed back to the
-- member because they may no longer change those fields (ADR 0024 §3),
-- with no content, for their next notice.
ALTER TABLE replica_draft_notices ADD COLUMN returned INTEGER NOT NULL DEFAULT 0
  CHECK (returned >= 0);
