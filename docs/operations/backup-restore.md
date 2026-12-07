# Backup and restore

This page covers backing up a Limiara server and restoring it onto a clean
install, for each backend. The device's own local workspaces are backed up
on the device instead ([ADR 0024](../adr/0024-limiara-on-device.md)).

Each backup is three things, kept together:

- the database: a dump, or a base backup with its write-ahead log;
- the object storage at the same point;
- a **backup manifest** that `api backup-manifest` prints. It records the
  backend, the newest core migration the database holds, the binary's
  version and the dump's SHA-256, so a restore onto a mismatched install, or
  of another dump than the manifest's, is refused before anything is
  changed.

Before a restored server takes traffic, `api preflight` checks it.

## The commands

The `api` binary runs these with the service's own configuration. Each
prints JSON. It exits with 0 when the check passes, 1 with `findings` when
it does not, and 2 when it is called wrongly. Nothing they print holds a
credential or tenant data: findings name roles, tables and migrations.

| Command | What it does |
| --- | --- |
| `api backup-manifest DUMP` | Prints the manifest for the database the configured URL reaches and the dump at `DUMP`. Keep it beside the backup. |
| `api restore-check MANIFEST DUMP` | Refuses a backup this install cannot take, reading no database. It refuses a dump whose SHA-256 is not the manifest's (`restore.dump_mismatch`), a different backend (`restore.backend_mismatch`), a newer schema than the binary knows (`restore.schema_newer`), a schema that is not a migration id (`restore.schema_unknown`), or an unknown manifest format (`restore.unknown_format`). |
| `api preflight` | Checks the server the configured URL reaches, as the API's own role. |

`api preflight` must run with the API's database URL, which connects as
`platform_app`, so it sees tenant isolation the way the API does. It checks
that:

- the backend is PostgreSQL. The server does not run on SQLite yet; see
  [SQLite](#sqlite).
- the newest core migration in the ledger is the binary's own, compared by
  number. If the database is older, run the migrations
  (`preflight.schema_older`). If it is newer, run a newer binary
  (`preflight.schema_newer`). If there are no migrations at all, restore the
  backup first (`preflight.schema_missing`). Core migrations are numbered
  from 0001 without gaps, so the ledger must hold as many as the newest
  one's number (`preflight.schema_gap`), and each must be a migration id
  (`preflight.schema_unknown`). The migrations themselves compare each
  applied migration's checksum.
- `platform_migrator`, `platform_app` and `platform_worker` exist and can log
  in, none is a superuser or bypasses row-level security, and none is a
  member of another role (`preflight.role_missing`,
  `preflight.role_privileged`, `preflight.role_cannot_log_in`,
  `preflight.role_member`). The report lists every role that is a superuser
  or bypasses row-level security (`privileged_roles`): compare it with the
  roles you provisioned. The restore's temporary role, `platform_restore`,
  must be gone (`preflight.restore_role_left`).
- every relation a runtime role can reach, by any table or column
  privilege, is a table with row-level security enabled and forced
  (`preflight.rls_missing`), not owned by a runtime role
  (`preflight.runtime_role_owns_table`). The platform-wide tables (accounts,
  sessions and sign-in state, the workspace list, the plugin catalogue and
  the migration ledger) are the exceptions: they hold no workspace's rows. A
  view, materialized view or foreign table a runtime role can reach is a
  finding (`preflight.unexpected_relation`): row-level security does not
  cover it, and the platform's schema has none.
- no function a runtime role can call runs as a superuser or a role that
  bypasses row-level security (`preflight.definer_privileged`).
- where the extension guard from role provisioning is installed, both of
  its event triggers are enabled and owned by a superuser
  (`preflight.guard_missing`).
- in read-only transactions, no tenant table shows `platform_app` a row it
  must not (`preflight.isolation_failed`): any row with no workspace set or
  with a workspace that does not exist, and another workspace's row, or a
  row of none, with each of the first 50 workspaces (`tenants_probed` in
  the report). If `platform_app` cannot read the workspace list, that is a
  finding (`preflight.tenants_unreadable`), and so is row-level security
  or a policy on it, which could hide a workspace from the probe
  (`preflight.tenants_hidden`). Each is tried with no plugin set and as
  each plugin whose id the table's policies name, in a quoted literal or
  an array literal. Only whether such a row exists is read, never a row. A table that
  cannot be probed is a finding of its own (`preflight.probe_failed`).

The probe finds a policy that lets rows through. It cannot prove there is
none: a policy can be written to leak only in a context the probe does not
try, and it only reads: a policy that lets a session write another
workspace's rows, or one for `platform_worker` alone, is not probed. The
restore below runs none of the backup's code as a superuser, and the
dump's digest keeps it from being swapped before `restore-check`.

## PostgreSQL

The bootstrap role runs backups and restores. That is the superuser the
PostgreSQL image creates (`platform_bootstrap` in Compose). The platform's
own roles cannot run them: every tenant table forces row-level security, so
only a superuser reads every row. Keep the bootstrap credentials out of the
API and the worker.

### Logical backups

A logical backup copies the database as it was at one moment, while the
server keeps running.

1. Dump the database as the bootstrap role, in the custom format:

   ```bash
   pg_dump --username=platform_bootstrap --format=custom \
     --file=platform.dump platform
   ```

   The dump holds the schema, data, policies, grants and default
   privileges. It does not hold the roles, which belong to the cluster; the
   restore provisions them again. Run no migrations while the backup is
   taken.

2. Write the manifest with the API's configuration:

   ```bash
   api backup-manifest platform.dump > platform-manifest.json
   ```

   Keep the manifest where whoever can change the dump cannot change it
   too: its digest is what tells a restore that the dump is the one
   backed up.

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

   A physical backup has no single dump file: keep a digest of the base
   backup's archive with it, and check it before recovering.
3. To recover, unpack the base backup into an empty data directory. Set
   `restore_command` and `recovery_target_time`, create `recovery.signal`,
   and start the server. A physical backup holds the roles and the whole
   cluster, so skip the provisioning step; still run the preflight check
   before serving traffic.

### Restoring onto a clean install

1. Install the same version of Limiara as the backup, or a newer one, and
   check the manifest against it before changing anything:

   ```bash
   api restore-check platform-manifest.json platform.dump
   ```

2. Start PostgreSQL with an empty `platform` database, and provision the
   roles as the bootstrap role. In Compose, the `provision-db-roles` service
   does this; elsewhere, run `infra/postgres/init/010_roles.sh` with the new
   passwords. Do not run the migrations yet.
3. Restore the dump with `infra/postgres/restore-backup.sh`, connected as
   the bootstrap role:

   ```bash
   PGUSER=platform_bootstrap PGDATABASE=platform \
     infra/postgres/restore-backup.sh platform.dump
   ```

   No code the backup holds runs as a superuser or as
   `platform_migrator`. A plugin migration runs as `platform_migrator` and
   can leave functions behind that a restore runs: loading a row runs a
   `CHECK` constraint, a domain's check or a generated column; creating an
   aggregate or a partition can run a domain's check; adding a foreign key
   can run a cast. Restored by a superuser, any of them would run as one;
   restored as `platform_migrator`, they could take its login. So the
   superuser restores nothing itself:

   1. It creates a temporary role, `platform_restore`. The role is not a
      superuser and not a member of `platform_migrator`. It bypasses
      row-level security so it can load every workspace's rows. It expires
      after `RESTORE_HOURS` (12) hours, in case the cleanup cannot run.
   2. It gives the database to itself for the duration, with `CREATE` for
      `platform_restore`, so backed-up code cannot change the database's
      settings for the superuser sessions that follow. What provisioning
      made `platform_migrator` own there, the `public` schema, is
      `platform_restore`'s until the end. Neither the database
      nor `platform_migrator`, `platform_app` or `platform_worker` may have
      settings of their own (`ALTER DATABASE/ROLE ... SET`) to start with,
      and the restore fails if any appear.
   3. `platform_restore` applies the backup's default privileges for
      `platform_migrator` first, while the database holds nothing of the
      backup's and nothing can run. For this step alone it is a member of
      `platform_migrator` without `SET`: it has its privileges, cannot act
      as it and cannot change its password.
   4. `platform_restore`, logged in as itself, restores the objects, then
      the rows, then the indexes, constraints, triggers and policies, each
      step in one transaction and with `--no-owner`, so it owns all of
      them and code the backup runs gets its rights only. It may log in
      only while a step runs, each time with a new random password that
      never reaches a command line or the server's statement log, so code
      that changes its password gains nothing. A role that only switched
      to it with `SET ROLE` could switch back.
   5. Whatever happened, the superuser gives what `platform_restore` owns
      to `platform_migrator`, drops the role and gives the database back
      to `platform_migrator`. Its own sessions take their role,
      `search_path` and other settings from the client, not the database.
   6. It compares the restored schema with the backup's: the objects, the
      privileges, the policies and row-level security. Code the backup ran
      while it loaded could have added a policy or a grant to a table it
      owned; if anything differs, the restore fails and names it.

   Before it starts, it refuses a database that is not a clean,
   provisioned install: the extension guard (#337) must be in place, the
   database may hold nothing provisioning does not make, and
   `platform_migrator` may own no other database. Every extension the
   backup has must be installed already, and a backup with large objects,
   which the platform never makes, is refused. With the guard, code the
   backup runs can neither install an extension nor hide an object in one,
   where `pg_dump` would not see it; the script also checks that
   extensions, their members, large objects and event triggers are as they
   were. A restore that fails, or whose result is refused, leaves the
   database to the bootstrap role and taking no connections, so nothing
   can use what the backup's code left behind.

   It restores only what `platform_migrator` owns and casts. Extensions,
   the extension guard, the roles and anything else a superuser owns come
   from provisioning, never from the backup; the script says how many
   entries it left out. The dump's own statements run
   as written, so restore only a dump this platform's backup made, checked
   with `restore-check` against its manifest, kept where only operators
   can change it. The temporary role needs a way to log in: allow it in
   `pg_hba.conf` only from where the script runs, ideally the local
   socket. If a step fails, the database is partly restored and takes no
   connections: drop it, provision a new one, and start again.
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

- code a plugin migration left behind ran as `platform_restore` and never
  as a superuser: a `CHECK` while the rows load, a `CHECK` pg_dump adds
  after them, an aggregate's initial value and a partition bound checked by
  a domain, and a cast a foreign key's check calls; that the same code
  could not change the database's settings, act as `platform_migrator`,
  change its password or give it settings, and that changing the
  temporary role's own password did not stop the restore; that a
  publication restores; and that the temporary role is gone and the
  database is `platform_migrator`'s again;
- every table holds the same rows as the source, and the schema, owners,
  privileges and policies are the source's;
- the tenant-isolation harness and the Contacts PostgreSQL tests pass;
- `restore-check` refuses a newer schema, another backend, a changed dump
  and a malformed schema;
- the preflight check reports forced row-level security turned off, a
  missing role, a newer schema, a missing core migration, visible rows, a
  policy that leaks only as a plugin, only for a real workspace or only
  rows of no workspace, a view, a column privilege on a table without
  row-level security, a role membership, a function that runs as a
  superuser, a leftover `platform_restore`, an unreadable workspace list
  and one with row-level security;
- a backup whose code adds a policy, or changes a function whose body has
  a line like pg_restore's own framing, while its rows load is refused
  once restored, leaves no temporary role, and leaves the database taking
  no connections;
- code the backup runs cannot hide a function in an extension or install
  one, and a restore over a database that is not a clean install is
  refused before anything changes.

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
