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
  number, rename your file to the next free number before you merge.
- **Never edit a file once it is merged**, not even a comment or a blank
  line. Each workspace file records a checksum of the whole file and
  refuses to open when it differs. Fix a mistake with a new migration.
- **No semicolons in comments, literals or quoted names.** The runner
  splits the file on every semicolon and runs each piece.
- **Comments are `--` lines placed before the statement they explain.**
  Start the file with a comment saying what the migration is for. Nothing
  follows the last semicolon, and block comments are not used.
- Every table carries `tenant_id`, and indexes start with it.

The crate's tests check these rules (`cargo test -p platform-objects --lib
store::sqlite::tests`). Files that are not `.sql`, like this one, are
ignored.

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

The steps before `0075` stay in the Rust source (`0072` was never used).
Their text is frozen by
the same checksum, so moving them into files would gain nothing and would
risk changing a byte.
