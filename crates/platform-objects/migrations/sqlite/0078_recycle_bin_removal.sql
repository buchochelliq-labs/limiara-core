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
