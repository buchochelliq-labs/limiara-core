# Backup and restore

This page covers backing up a Limiara server and restoring it onto a clean
install, for each backend. The device's own local workspaces are backed up
on the device instead ([ADR 0024](../adr/0024-limiara-on-device.md)).

Each backup is three things, kept together:

- the database: a dump, or a base backup with its write-ahead log;
- the object storage at the same point;
- a **backup manifest** that `api backup-manifest` prints. It records the
  backend, the newest core migration the database holds, and the binary's
  version, so a restore onto a mismatched install is refused before anything
  is changed.

Before a restored server takes traffic, `api preflight` checks it.

## The commands

The `api` binary runs these with the service's own configuration. Each
prints JSON. It exits with 0 when the check passes, 1 with `findings` when
it does not, and 2 when it is called wrongly. Nothing they print holds a
credential or tenant data: findings name roles, tables and migrations.

| Command | What it does |
| --- | --- |
| `api backup-manifest` | Prints the manifest for the database the configured URL reaches. Keep it beside the backup. |
| `api restore-check MANIFEST` | Refuses a backup this install cannot take, reading no database. It refuses a different backend (`restore.backend_mismatch`), a newer schema than the binary knows (`restore.schema_newer`), or an unknown manifest format (`restore.unknown_format`). |
| `api preflight` | Checks the server the configured URL reaches, as the API's own role. |

`api preflight` must run with the API's database URL, which connects as
`platform_app`, so it sees tenant isolation the way the API does. It checks
that:

- the backend is PostgreSQL. The server does not run on SQLite yet; see
  [SQLite](#sqlite).
- the newest core migration in the ledger is the binary's own. If the
  database is older, run the migrations (`preflight.schema_older`). If it is
  newer, run a newer binary (`preflight.schema_newer`). If there are no
  migrations at all, restore the backup first (`preflight.schema_missing`).
- `platform_migrator`, `platform_app` and `platform_worker` exist and can log
  in, and neither runtime role is a superuser or bypasses row-level security
  (`preflight.role_missing`, `preflight.role_privileged`,
  `preflight.role_cannot_log_in`).
- every table with a `tenant_id` column that a runtime role can reach has
  row-level security enabled and forced (`preflight.rls_missing`), and is not
  owned by a runtime role (`preflight.runtime_role_owns_table`). The
  migration ledger is the one exception: its rows belong to the platform,
  not to a workspace.
- in a read-only transaction, no tenant table shows a row to `platform_app`
  with no workspace set, or with a workspace that does not exist
  (`preflight.isolation_failed`). Only whether a row is visible is read,
  never a row.

## PostgreSQL

The bootstrap role runs backups and restores. That is the superuser the
PostgreSQL image creates (`platform_bootstrap` in Compose). The platform's
own roles cannot run them: every tenant table forces row-level security, so
only a superuser reads every row. Keep the bootstrap credentials out of the
API and the worker.

### Logical backups

A logical backup copies the database as it was at one moment, while the
server keeps running.

1. Write the manifest with the API's configuration:

   ```bash
   api backup-manifest > platform-manifest.json
   ```

2. Dump the database as the bootstrap role, in the custom format:

   ```bash
   pg_dump --username=platform_bootstrap --format=custom \
     --file=platform.dump platform
   ```

   The dump holds the schema, data, policies, grants and default
   privileges. It does not hold the roles, which belong to the cluster; the
   restore provisions them again.

3. Note the time, and take the object storage's version at that moment
   (see [Object storage](#object-storage)).

### Point-in-time recovery

Point-in-time recovery restores the database to any moment covered by the
write-ahead log, not only to when a dump was taken.

1. Archive the write-ahead log. Set `archive_mode = on` and an
   `archive_command` that copies each segment to storage the database server
   cannot delete from.
2. Take a base backup on a schedule:

   ```bash
   pg_basebackup --username=platform_bootstrap --pgdata=base \
     --format=tar --wal-method=stream --checkpoint=fast
   ```

   Write the manifest with `api backup-manifest` when you take each base
   backup.
3. To recover, unpack the base backup into an empty data directory. Set
   `restore_command` and `recovery_target_time`, create `recovery.signal`,
   and start the server. A physical backup holds the roles and the whole
   cluster, so skip the provisioning step; still run the preflight check
   before serving traffic.

### Restoring onto a clean install

1. Install the same version of Limiara as the backup, or a newer one, and
   check the manifest against it before changing anything:

   ```bash
   api restore-check platform-manifest.json
   ```

2. Start PostgreSQL with an empty `platform` database, and provision the
   roles as the bootstrap role. In Compose, the `provision-db-roles` service
   does this; elsewhere, run `infra/postgres/init/010_roles.sh` with the new
   passwords. Do not run the migrations yet.
3. Restore the dump as the bootstrap role, in one transaction:

   ```bash
   pg_restore --username=platform_bootstrap --dbname=platform \
     --clean --if-exists --exit-on-error --single-transaction platform.dump
   ```

   `--clean` replaces the objects provisioning made with the backup's own
   objects.
4. Provision the roles again. This sets the new passwords and the core
   grants over the restored objects.
5. Run the migrations as `platform_migrator`. In Compose, that is
   `docker compose run --rm migrate`. A backup from an older version is
   brought up to this binary's schema; one at the same version applies
   nothing.
6. Run the preflight check with the API's configuration. Point traffic at
   the server only once it passes:

   ```bash
   api preflight
   ```

`scripts/test-postgres-backup-restore.sh` runs these steps against two
disposable clusters, using `scripts/local-postgres.sh`. It then checks that:

- every table holds the same rows as the source;
- the tenant-isolation harness and the Contacts PostgreSQL tests pass;
- the preflight check reports forced row-level security turned off, a
  missing role, a newer schema, and visible rows.

## SQLite

ADR 0013 adds SQLite for single-node, desktop and evaluation installs, with
one database file per workspace. The server does not run on it yet: its
kernel stores (identity, workspace access, the plugin registry, audit and
the outbox, the inbox, jobs and UI publications) are implemented only for
PostgreSQL. So the service refuses to start on SQLite, and `api preflight`
and `api backup-manifest` answer `operations.backend_unavailable`. The
backup steps for SQLite servers come with that support:

- each workspace file is copied with SQLite's online backup, or
  `VACUUM INTO`, while the service runs, never with a raw file copy;
- the file set is restored as a whole;
- the preflight check opens every file, runs `PRAGMA integrity_check`, and
  checks that each file belongs to the workspace it is named for.

## DuckDB

DuckDB files hold analytics only. They are rebuilt from the events and read
models, so they are neither backed up nor restored. After a restore, delete
the files under `platform.analytics.duckdb_directory`, and the analytics
rebuild them.

## Object storage

Turn on bucket versioning, and replicate the bucket to another region or
account. Versioning keeps each object as it was at every moment, so the
storage can be read as it was when the database was backed up:

- for a logical backup, at the time the dump started;
- for point-in-time recovery, at the recovery target time.

Restore the objects as they were at that moment. Objects written after it
are not referenced by the restored database and can be removed.
