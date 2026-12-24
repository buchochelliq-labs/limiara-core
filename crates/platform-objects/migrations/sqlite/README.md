# Workspace-file migrations, one per file

Each file here is one schema change that every workspace file (SQLite)
gets, applied after the frozen steps `0001` to `0074` in
`src/store/sqlite.rs`. The build script lists this directory, so adding a
migration is adding one file. Nothing else is edited.

## Rules

- **One file per migration**, named `NNNN_name.sql`: four digits, an
  underscore, then lowercase letters, digits and underscores. The name
  without `.sql` is the migration's id.
- **The number is unique and above every earlier one**, starting at `0075`.
  Files run in file-name order. If another change merged first with your
  number, or with a higher one, rename your file to the next free number
  before you merge.
- **Never edit a file once it is merged**, not even a comment or a blank
  line. Each workspace file records a checksum of the whole file and
  refuses to open when it differs. Fix a mistake with a new migration.
- **No semicolons in comments, literals or quoted names.** The runner
  splits the file on every semicolon and runs each piece.
- **No triggers or other `BEGIN ... END` bodies**, for the same reason: the
  statements inside one end with semicolons. The word `BEGIN` is refused
  anywhere outside a comment.
- **Comments are `--` lines placed before the statement they explain.**
  The file starts with a `-- ` comment saying what the migration is for.
  Nothing follows the last semicolon, and block comments are not used.
- Every table carries `tenant_id`, and indexes start with it. The exception
  is `record_references_record_idx` (`0078`), which starts with `record_id`:
  a file holds one workspace and SQLite keeps no statistics here, so an index
  on `(tenant_id, record_id, ...)` was chosen to walk every reference in the
  order of `record_id` for reads that should look up a target and sort. Its
  second column is `tenant_id`, and every read still names the workspace.

## What checks the rules

- The build stops, naming the file, on a `.sql` file that is not named
  `NNNN_name.sql`, is a link or a directory, repeats a number, or is
  numbered `0074` or below.
- The crate's tests (`cargo test -p platform-objects --lib
  store::sqlite::tests`) check the order across the frozen steps and the
  files, the opening comment, and everything in the rules above about
  semicolons, `BEGIN` and comments.
- On a pull request, `scripts/check-migration-numbers.sh` fails when a new
  file is not numbered above the newest on the branch it merges into, or
  when a merged file is changed, renamed or removed.
- Review checks the rest: `tenant_id` on every table, and tenant-first
  indexes.

Files that are not `.sql` are ignored: this page, and `.gitkeep`, which
keeps the directory in the repository (the build needs it) if this page is
ever removed.

Numbers have four digits, so they end at `9999`. The crate's test fixture,
`tests/fixtures/sqlite_migrations/9001_migration_fixture.sql`, is numbered
far above the real files so that it always runs last; it is compiled into
the crate's tests only.

## Example

```sql
-- Notes a member pins to a record.
CREATE TABLE record_pins (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
-- Lists a workspace's pins.
CREATE INDEX record_pins_tenant_idx ON record_pins (tenant_id, id);
```

## Why the earlier steps are not files

The steps before `0075` stay in the Rust source (`0072` was never used).
Their text is frozen by the same checksum, so moving them into files would
gain nothing and would risk changing a byte.
