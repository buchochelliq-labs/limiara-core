# Database migrations

The one-shot `migrate` Compose service applies lexically ordered core SQL files
from `crates/platform-db/migrations` before applying migrations for enabled
plugins. Enabled plugins are selected with `PLATFORM_ENABLED_PLUGINS` as a
comma-separated list of directory names under `plugins` (the local default is
`contacts`). Enabled plugins and the files within each plugin are applied in
lexical order. The API and worker wait for this service to complete successfully.

Run migrations independently with:

```bash
docker compose run --rm migrate
```

The database-owning `platform_migrator` role performs DDL. Request-serving
runtime services use the non-owner `platform_app` role. Background processing
uses the non-owner `platform_worker` role, which has no direct access to tenant
tables and can execute only bounded plugin recovery, outbox claim, settlement,
and backlog routines.
Neither runtime role owns tables or can bypass RLS.

Compose runs the idempotent `provision-db-roles` one-shot service before every
`migrate` run. This is required for upgrades as well as fresh databases:
PostgreSQL image entrypoint scripts run only when a volume is first created, so
new runtime roles must not depend on entrypoint initialization being replayed.
The one-shot service connects with the bootstrap identity, creates or rotates
the bounded roles, updates default privileges and explicit core capabilities,
and exits before the migration owner applies SQL. It never blanket-grants over
existing plugin objects, so deliberate plugin table and function ACLs survive
credential rotation.

## Adding a migration

A database change is one new file. No shared list or constant is edited, so
two changes in progress at the same time do not touch the same lines.

### Server (PostgreSQL)

Add `crates/platform-db/migrations/NNNN_name.sql`: four digits, an underscore,
then lowercase letters, digits and underscores. The number is one above the
newest file. That is all:

- the migration service applies the files in lexical order;
- the newest file name is the schema version a build expects
  (`platform_db::CORE_MIGRATION_SENTINEL`). The crate's build script derives
  it from the directory, so readiness (`/health/ready`) and
  `api preflight` (`preflight.schema_older`, `preflight.schema_newer`,
  `preflight.schema_gap`) follow the new file without another edit;
- the build stops, naming the file, on a `.sql` file that is not named this
  way, is a link or a directory, or repeats a number;
- a unit test in `platform-db` fails when the numbers have a gap.

### Workspace files (SQLite)

The object engine's tables in each workspace file, on a phone and wherever
SQLite is the backend ([ADR 0013](../adr/0013-swappable-storage-backends.md)),
change the same way. Add
`crates/platform-objects/migrations/sqlite/NNNN_name.sql`, numbered above
every earlier step. The crate's build script lists the directory in file-name
order and appends the files to `SQLITE_MIGRATIONS` after the steps `0001` to
`0074`, which stay in `crates/platform-objects/src/store/sqlite.rs`. New files
start at `0075`.

The runner splits a migration on every semicolon and runs each piece, and it
records a SHA-256 checksum of the whole file in the workspace file's ledger.
So, in these files:

- no semicolon appears in a comment, a literal or a quoted name;
- there are no triggers or other `BEGIN ... END` bodies, whose statements
  end with semicolons;
- comments are `--` lines placed before the statement they explain, the
  file starts with one saying what it is for, and nothing follows the last
  semicolon;
- a merged file is never edited, not even a comment: a workspace file that
  applied it refuses to open when the checksum differs. Fix a mistake with a
  new migration.

The directory's `README.md` repeats these rules and says what checks each.
The build stops on a file that is misnamed, is a link or a directory, repeats
a number, or is numbered `0074` or below. The crate's tests check the
semicolon, `BEGIN` and comment rules, apply a file through a real workspace
file, and guard the frozen steps.

The steps `0001` to `0074` (there is no `0072`) are not moved into files.
Their text is frozen by the same checksum, on every workspace file that
exists, so moving them would gain nothing and would risk changing a byte. A
test holds one digest over all of them and fails when a step is edited, or
when a step is added to that list instead of the directory.

### When two changes take the same number, or merge out of order

Two branches can still choose the same next number. Git reports no conflict,
because the files have different names. A later migration must also never be
numbered below a merged one: a database that already applied the higher
number would apply the lower one after it, while a new database applies them
in file order. Neither runner refuses that, because a refusal would leave a
database that cannot be opened or migrated at all.

Three things catch it:

- on every pull request, the `migration-numbers` check
  (`bash scripts/check-migration-numbers.sh origin/main`) fails when a file
  the branch adds, in either directory, is not numbered above the newest on
  the branch it merges into, or when the branch changes, renames or removes
  a migration that is already there;
- two files with the same number stop the build of the merged result, which
  names both;
- the tests fail on a repeated or missing server number.

The check runs when the pull request is pushed, against the base branch as
it is then. If another migration merges afterwards, merge the base branch
into yours, or re-run the check, before merging. Then rename your file to
the next free number. A file that has merged keeps its name.

## Extensions and what a plugin migration may not do

Only the bootstrap role installs, updates or removes PostgreSQL extensions, so
a plugin can never install database code. The `provision-db-roles` service
runs as the bootstrap superuser before every `migrate` run. It installs
`pgcrypto`, the one extension the core needs, and the database guard
described below. When a future core version needs another extension, it is
added to `infra/postgres/init/010_roles.sql.tmpl`, not to a migration.

The guard is two event triggers, `platform_refuse_extension_changes` and
`platform_refuse_extension_drops`. They refuse `CREATE EXTENSION`,
`ALTER EXTENSION` and `DROP EXTENSION` from any session whose login role is
not a superuser, whatever runs the statement: a migration, a `DO` block, SQL
built at run time, or a runtime role. The statement fails with
`extension changes are refused` and its transaction rolls back.
`CREATE EXTENSION IF NOT EXISTS` passes when the extension is already
installed, which is what the core's first migration runs.

The guard's function lives in the `platform_guard` schema, which belongs to
the bootstrap role, so the roles it refuses cannot replace it. Provisioning
takes over the schema and the function if they already exist, and stops if
anything else in the schema belongs to a role that is not a superuser. Only a
superuser can alter or drop an event trigger, or set
`session_replication_role`, which would turn the triggers off.

A plugin migration is any migration from an enabled plugin's directory,
whatever its manifest says: an enabled plugin whose manifest claims the
platform's own id, `platform.core`, is refused with
`plugin_migration_refused` before anything is applied.

The runner also reads each plugin migration before applying it
(`infra/postgres/check-plugin-migration.awk`). It refuses the migration with
`plugin_migration_refused`, naming each line, when it holds any of these:

- an extension statement;
- transaction control: `BEGIN`, `START`, `COMMIT`, `END`, `ROLLBACK`,
  `ABORT`, `SAVEPOINT`, `RELEASE` or `PREPARE TRANSACTION`. Each migration is
  applied in one transaction with its ledger row, so a statement that ended
  that transaction would commit part of it without that row;
- `LOAD`;
- a psql meta-command.

The check reads SQL tokens, so it ignores letter case, spacing, line breaks
and comments. It does not match words inside comments, quoted strings or
quoted identifiers. It does read the bodies of functions and `DO` blocks.
This check gives an early answer that names the line; it is not the
boundary. The guard enforces extensions in the database. A plugin migration
reaches the server as one command string that psql sends without reading it
for meta-commands, so a backslash command in one is a syntax error. A command-line argument holds
at most 128 KiB on Linux, so a plugin migration may be at most 120,000 bytes;
split a larger one into several files.

`bash scripts/check-plugin-migrations.sh` runs the same file check over every
plugin migration in the checkout. CI runs it from
`scripts/test-plugin-migration-check.sh`, which also tests the check against
its fixtures, both with the system's awk and with BusyBox's, the awk the
migration image runs. `scripts/test-postgres-migrations.sh` tests the runner
and the guard against a database.

Plugin migrations still run as `platform_migrator`, which owns the database
and the migration ledger. Running them as a role that owns neither is a
follow-up ([#348](https://github.com/buchochelliq-labs/limiara-core/issues/348)).

## Tenant-RLS assurance rollout

Core migration `0009_tenant_rls_assurance.sql` requires `platform_worker` to
exist. Always invoke migrations through Compose, or run the role-provisioning
step first when operating the migration runner elsewhere. The migration forces
RLS on the remaining tenant tables, makes audit and outbox identity
`(tenant_id, id)`, and installs the bounded background-worker capabilities.
Contacts migration `0003_tenant_scoped_cursor_identity.sql` applies the same
tenant-scoped identity rule to cursor hashes.

As a one-time upgrade repair, 0009 revokes function `EXECUTE` from `PUBLIC`,
`platform_app`, and `platform_worker` across every existing non-system schema,
then regrants only the declared core capabilities. If a plugin intentionally
exports a database function to a runtime role, add a new, lexically later
plugin migration that grants that exact function to the exact role. An older,
already-ledgered plugin migration will not rerun after 0009, and a manual grant
is not a durable substitute. Do not grant plugin functions to `PUBLIC`.

Each successful file is recorded in `plugin_migration_ledger` with its plugin
ID, filename, and SHA-256 checksum. Re-running an unchanged migration is a
no-op. Never edit an applied file: checksum drift stops startup and reports the
affected file. Restore that file and add a new, lexically later migration.
Failed migrations are rolled back together with their ledger entry, so fix the
reported SQL file and rerun the migration service.

The integration gate exercises fresh installation, repeat execution, checksum
drift, transactional failure recovery, runtime-role reprovisioning, and the
application-role tenant-isolation harness:

```bash
bash scripts/test-postgres-migrations.sh
```

## Moving Contacts to the object engine

The `api` binary also runs the steps of the Contacts move to the object engine
([ADR 0035](../adr/0035-contacts-on-the-object-engine.md) §2), with the same
reports and codes as `POST .../contacts/migration`
([Contacts API](../api/contacts.md#moving-to-the-object-engine)), but outside a
request's time limit:

```bash
api contacts-migration <dry-run|start|catch-up|verify|status|rollback|cutover> \
  --workspace <workspace id> --actor <administrator's user id> [--accept-losses]
```

`--accept-losses` is for `rollback` only: after cutover it accepts the losses
a `contacts.migration_rollback_lossy` refusal listed.

It reads the API's configuration, connects as the application role, so forced
row-level security applies as it does for requests, and works on one workspace.
The actor must be a member of that workspace holding `platform.plugins.manage`,
and is named in the engine's evidence. The report, or the problem with its
`code`, is printed to standard output as JSON. The exit status is 0 when the
step ran, 1 when it was refused or failed (the cause goes to standard error),
and 2 for a usage or actor error. Run one step at a time per workspace: a copy,
catch-up, cutover and rollback should not overlap.

`rollback` needs no setting, so a workspace can always be handed back within
its window. `cutover` is refused (`contacts.migration_cutover_unavailable`) unless the
configuration turns it on, which a deployment does when it is ready to move
workspaces, one at a time:

```yaml
platform:
  migrations:
    cutover_enabled: true   # or PLATFORM__PLATFORM__MIGRATIONS__CUTOVER_ENABLED=true
```

On PostgreSQL, the worker must be running so the activity timeline keeps
up; a cutover waits up to 30 seconds for it and otherwise lets writes resume
with `contacts.migration_activity_behind`.

