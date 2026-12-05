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

