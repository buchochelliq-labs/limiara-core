-- A test fixture in the one-file-per-migration layout: never shipped,
-- only applied by this crate's tests (see migrations/sqlite/README.md).
-- A comment is part of the statement that follows it.
CREATE TABLE migration_fixture (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
-- A comment between two statements belongs to the second.
CREATE INDEX migration_fixture_tenant_idx ON migration_fixture (tenant_id, id);
