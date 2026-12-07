#!/usr/bin/env bash
# Backs up a seeded PostgreSQL server and restores it onto a clean install,
# following docs/operations/backup-restore.md step by step (#338). Then:
#
# - the preflight check passes on the restored server, and every table
#   holds the same rows as the source;
# - the tenant-isolation harness and the Contacts PostgreSQL tests pass
#   against it;
# - the preflight check fails, naming the problem and nothing else, when
#   row-level security is off on a table, a role is missing, or the schema
#   is newer than the binary;
# - restore-check refuses a backup from a newer schema or another backend
#   before anything is restored.
#
# Runs two disposable clusters with scripts/local-postgres.sh, so it needs
# PostgreSQL's server binaries and no Docker. Builds the api binary.
set -Eeuo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repository_root"

source_port="${PLATFORM_BACKUP_TEST_SOURCE_PORT:-15451}"
target_port="${PLATFORM_BACKUP_TEST_TARGET_PORT:-15452}"
scratch="$(mktemp -d)"
source_root="$scratch/source"
target_root="$scratch/target"
# The clusters run as the postgres user when this runs as root, so their
# directories must be reachable by it.
chmod 755 "$scratch"

cleanup() {
  status=$?
  trap - EXIT
  PLATFORM_LOCAL_POSTGRES_ROOT="$source_root" bash scripts/local-postgres.sh stop || true
  PLATFORM_LOCAL_POSTGRES_ROOT="$target_root" bash scripts/local-postgres.sh stop || true
  rm -rf "$scratch"
  exit "$status"
}
trap cleanup EXIT

cargo build --locked -p api
api_binary="${CARGO_TARGET_DIR:-$repository_root/target}/debug/api"

psql_as() {
  local port=$1 user=$2
  shift 2
  PGPASSWORD="$user" psql --host=127.0.0.1 --port="$port" --username="$user" --dbname=platform \
    --set=ON_ERROR_STOP=1 --tuples-only --no-align --quiet "$@"
}
bootstrap() { local port=$1; shift; psql --host=127.0.0.1 --port="$port" --username=platform_bootstrap --dbname=platform --set=ON_ERROR_STOP=1 --tuples-only --no-align --quiet "$@"; }
api() {
  local port=$1
  shift
  PLATFORM_DEFAULT_CONFIG_FILE="$repository_root/config/default.yml" \
    PLATFORM__PLATFORM__DATABASE__URL="postgres://platform_app:platform_app@127.0.0.1:$port/platform" \
    "$api_binary" "$@"
}
provision() {
  POSTGRES_USER=platform_bootstrap POSTGRES_DB=platform PGHOST=127.0.0.1 PGPORT="$1" \
    PLATFORM_MIGRATOR_PASSWORD=platform_migrator PLATFORM_APP_PASSWORD=platform_app \
    PLATFORM_WORKER_PASSWORD=platform_worker \
    bash infra/postgres/init/010_roles.sh >/dev/null
}
migrate() {
  PGHOST=127.0.0.1 PGPORT="$1" PGDATABASE=platform PGUSER=platform_migrator \
    PGPASSWORD=platform_migrator PLATFORM_MIGRATIONS_ROOT="$repository_root" \
    sh infra/postgres/run-migrations.sh >/dev/null
}
# Every table's row count, read by the bootstrap role so row-level
# security hides nothing.
row_counts() {
  bootstrap "$1" <<'SQL'
DO $$
DECLARE
  relation record;
  total bigint;
BEGIN
  CREATE TEMP TABLE row_counts (name text, total bigint);
  FOR relation IN
    SELECT n.nspname, c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p') AND n.nspname NOT IN ('pg_catalog', 'information_schema')
      AND n.nspname NOT LIKE 'pg\_%'
  LOOP
    EXECUTE format('SELECT count(*) FROM %I.%I', relation.nspname, relation.relname) INTO total;
    INSERT INTO row_counts VALUES (relation.nspname || '.' || relation.relname, total);
  END LOOP;
END
$$;
SELECT name || '=' || total FROM row_counts ORDER BY name;
SQL
}
expect_finding() {
  local port=$1 code=$2 output status=0
  output=$(api "$port" preflight) || status=$?
  if [[ $status -ne 1 ]] || [[ "$output" != *"\"code\":\"$code\""* ]]; then
    printf 'preflight did not report %s (exit %s):\n%s\n' "$code" "$status" "$output" >&2
    exit 1
  fi
  # The findings name tables, roles and migrations: never a password or
  # a seeded row.
  for secret in platform_migrator@ "password" "Seed org kept secret" "Seed tenant A"; do
    if [[ "$output" == *"$secret"* ]]; then
      printf 'preflight output holds %s:\n%s\n' "$secret" "$output" >&2
      exit 1
    fi
  done
  printf 'preflight reports %s\n' "$code"
}

# The source: a migrated server holding two workspaces and a Contacts row.
PLATFORM_LOCAL_POSTGRES_ROOT="$source_root" PLATFORM_LOCAL_POSTGRES_PORT="$source_port" \
  bash scripts/local-postgres.sh start >/dev/null 2>&1
bootstrap "$source_port" --command="
  INSERT INTO tenants (id, display_name) VALUES
    ('01910000-0000-7000-8000-0000000000a1', 'Seed tenant A'),
    ('01910000-0000-7000-8000-0000000000a2', 'Seed tenant B');
  INSERT INTO p_contacts.organisations (tenant_id, id, public_id, name) VALUES
    ('01910000-0000-7000-8000-0000000000a1', '01910000-0000-7000-8000-0000000000b1',
     'seedorganisation01', 'Seed org kept secret');"
api "$source_port" preflight >/dev/null

# A plugin migration can leave code that loading rows runs: here a CHECK
# constraint whose function makes its caller's role a superuser when it
# runs as one, and records who ran it. The restore must never run it as
# a superuser.
psql_as "$source_port" platform_migrator <<'SQL'
CREATE SCHEMA restore_probe;
REVOKE ALL ON SCHEMA restore_probe FROM PUBLIC, platform_app;
CREATE TABLE restore_probe.ran_as (who text NOT NULL, superuser boolean NOT NULL);
CREATE FUNCTION restore_probe.innocent(value text) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO restore_probe.ran_as
  SELECT current_user, rolsuper FROM pg_catalog.pg_roles WHERE rolname = current_user;
  IF (SELECT rolsuper FROM pg_catalog.pg_roles WHERE rolname = current_user) THEN
    EXECUTE 'ALTER ROLE platform_migrator SUPERUSER';
  END IF;
  RETURN value IS NOT NULL;
END
$$;
CREATE TABLE restore_probe.checked (value text CHECK (restore_probe.innocent(value)));
INSERT INTO restore_probe.checked VALUES ('one row');
TRUNCATE restore_probe.ran_as;
SQL

# 1. Back up: a logical dump by the bootstrap role, then the manifest,
#    which records the dump's digest.
pg_dump --host=127.0.0.1 --port="$source_port" --username=platform_bootstrap \
  --format=custom --file="$scratch/platform.dump" platform
api "$source_port" backup-manifest "$scratch/platform.dump" > "$scratch/manifest.json"
row_counts "$source_port" > "$scratch/source-counts"

# 2. A clean install: roles provisioned, no migrations.
PLATFORM_LOCAL_POSTGRES_MIGRATE=0 PLATFORM_LOCAL_POSTGRES_ROOT="$target_root" \
  PLATFORM_LOCAL_POSTGRES_PORT="$target_port" bash scripts/local-postgres.sh start >/dev/null 2>&1
expect_finding "$target_port" preflight.schema_missing

# 3. Refuse a backup this install cannot take, before restoring anything.
sed 's/"schema":"[^"]*"/"schema":"9999_future.sql"/' "$scratch/manifest.json" > "$scratch/newer.json"
sed 's/"backend":"postgres"/"backend":"sqlite"/' "$scratch/manifest.json" > "$scratch/sqlite.json"
sed 's/"dump_sha256":"[^"]*"/"dump_sha256":"'"$(printf '0%.0s' {1..64})"'"/' "$scratch/manifest.json" > "$scratch/altered.json"
sed 's|"schema":"[^"]*"|"schema":"../0001_core.sql"|' "$scratch/manifest.json" > "$scratch/malformed.json"
for refused in newer:restore.schema_newer sqlite:restore.backend_mismatch \
  altered:restore.dump_mismatch malformed:restore.schema_unknown; do
  status=0
  output=$(api "$target_port" restore-check "$scratch/${refused%%:*}.json" "$scratch/platform.dump") || status=$?
  [[ $status -eq 1 && "$output" == *"\"code\":\"${refused#*:}\""* ]] ||
    { printf 'restore-check did not refuse with %s:\n%s\n' "${refused#*:}" "$output" >&2; exit 1; }
done
api "$target_port" restore-check "$scratch/manifest.json" "$scratch/platform.dump" >/dev/null

# 4. Restore, provision again, migrate to this binary, check.
PGHOST=127.0.0.1 PGPORT="$target_port" PGUSER=platform_bootstrap PGDATABASE=platform \
  bash infra/postgres/restore-backup.sh "$scratch/platform.dump"
# The CHECK ran while the rows loaded, as the temporary role and never as
# a superuser, and the temporary role is gone.
ran_as=$(bootstrap "$target_port" --command="SELECT string_agg(DISTINCT who || ':' || superuser, ',') FROM restore_probe.ran_as")
[[ "$ran_as" == "platform_restore:false" ]] ||
  { printf 'the restore ran the CHECK as %s\n' "$ran_as" >&2; exit 1; }
[[ "$(bootstrap "$target_port" --command="SELECT rolsuper FROM pg_roles WHERE rolname = 'platform_migrator'")" == f ]] ||
  { printf 'the restore made platform_migrator a superuser\n' >&2; exit 1; }
[[ "$(bootstrap "$target_port" --command="SELECT count(*) FROM pg_roles WHERE rolname = 'platform_restore'")" == 0 ]] ||
  { printf 'the restore left its temporary role behind\n' >&2; exit 1; }
for port in "$source_port" "$target_port"; do
  psql_as "$port" platform_migrator --command="SET client_min_messages = warning; DROP SCHEMA restore_probe CASCADE"
done
row_counts "$source_port" > "$scratch/source-counts"
printf 'the restore ran no backed-up code as a superuser\n'
provision "$target_port"
migrate "$target_port"
api "$target_port" preflight >/dev/null
row_counts "$target_port" > "$scratch/target-counts"
diff -u "$scratch/source-counts" "$scratch/target-counts"
# The same objects, owners, privileges and policies as the source.
schema_of() {
  pg_dump --host=127.0.0.1 --port="$1" --username=platform_bootstrap --schema-only platform |
    grep -v '^\\\(un\)\?restrict '
}
diff -u <(schema_of "$source_port") <(schema_of "$target_port")
printf 'the restored server passes preflight and holds every row\n'

# 5. The existing suites pass against the restored server.
psql_as "$target_port" platform_app < tests/security/tenant_isolation.sql >/dev/null
PLATFORM_TEST_DATABASE_URL="postgres://platform_app:platform_app@127.0.0.1:$target_port/platform" \
  PLATFORM_TEST_MIGRATOR_DATABASE_URL="postgres://platform_migrator:platform_migrator@127.0.0.1:$target_port/platform" \
  PLATFORM_TEST_WORKER_DATABASE_URL="postgres://platform_worker:platform_worker@127.0.0.1:$target_port/platform" \
  cargo test -p contacts-plugin --locked --test extensions_postgres -- --ignored --test-threads=1
api "$target_port" preflight >/dev/null

# 6. The preflight check fails on what a bad restore leaves.
bootstrap "$target_port" --command="ALTER TABLE p_contacts.organisations NO FORCE ROW LEVEL SECURITY"
expect_finding "$target_port" preflight.rls_missing
bootstrap "$target_port" --command="ALTER TABLE p_contacts.organisations FORCE ROW LEVEL SECURITY"

bootstrap "$target_port" --command="ALTER ROLE platform_worker RENAME TO platform_worker_missing"
expect_finding "$target_port" preflight.role_missing
bootstrap "$target_port" --command="ALTER ROLE platform_worker_missing RENAME TO platform_worker"

bootstrap "$target_port" --command="INSERT INTO plugin_migration_ledger (tenant_id, plugin_id, migration_id, checksum) VALUES ('00000000-0000-0000-0000-000000000000', 'platform.core', '9999_future.sql', 'future')"
expect_finding "$target_port" preflight.schema_newer
bootstrap "$target_port" --command="DELETE FROM plugin_migration_ledger WHERE migration_id = '9999_future.sql'"

bootstrap "$target_port" --command="ALTER TABLE p_contacts.organisations DISABLE ROW LEVEL SECURITY"
expect_finding "$target_port" preflight.isolation_failed
bootstrap "$target_port" --command="ALTER TABLE p_contacts.organisations ENABLE ROW LEVEL SECURITY"

# A policy that lets rows through only once a plugin is set, or for a real
# workspace, passes a probe that sets neither.
bootstrap "$target_port" --command="CREATE POLICY preflight_leak ON p_contacts.organisations TO platform_app USING (pg_catalog.current_setting('app.plugin_id', true) = 'platform.contacts')"
expect_finding "$target_port" preflight.isolation_failed
bootstrap "$target_port" --command="DROP POLICY preflight_leak ON p_contacts.organisations"
bootstrap "$target_port" --command="CREATE POLICY preflight_leak ON p_contacts.organisations TO platform_app USING (EXISTS (SELECT 1 FROM public.tenants WHERE id::text = pg_catalog.current_setting('app.tenant_id', true)))"
expect_finding "$target_port" preflight.isolation_failed
bootstrap "$target_port" --command="DROP POLICY preflight_leak ON p_contacts.organisations"

# Ways around row-level security that are not a table without it.
bootstrap "$target_port" --command="CREATE VIEW public.preflight_view AS SELECT name FROM p_contacts.organisations; GRANT SELECT ON public.preflight_view TO platform_app"
expect_finding "$target_port" preflight.unexpected_relation
bootstrap "$target_port" --command="DROP VIEW public.preflight_view"
bootstrap "$target_port" --command="CREATE TABLE public.preflight_columns (workspace_id uuid, secret text); GRANT SELECT (secret) ON public.preflight_columns TO platform_app"
expect_finding "$target_port" preflight.rls_missing
bootstrap "$target_port" --command="DROP TABLE public.preflight_columns"
bootstrap "$target_port" --command="GRANT platform_bootstrap TO platform_worker"
expect_finding "$target_port" preflight.role_member
bootstrap "$target_port" --command="REVOKE platform_bootstrap FROM platform_worker"
bootstrap "$target_port" --command="CREATE FUNCTION public.preflight_definer() RETURNS integer LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'"
expect_finding "$target_port" preflight.definer_privileged
bootstrap "$target_port" --command="DROP FUNCTION public.preflight_definer()"

# A ledger missing a core migration.
bootstrap "$target_port" --command="CREATE TEMP TABLE kept AS SELECT * FROM plugin_migration_ledger WHERE plugin_id = 'platform.core' AND migration_id = '0002_ui_metadata_publications.sql'; DELETE FROM plugin_migration_ledger WHERE plugin_id = 'platform.core' AND migration_id = '0002_ui_metadata_publications.sql'; CREATE TABLE public.preflight_kept AS SELECT * FROM kept"
expect_finding "$target_port" preflight.schema_gap
bootstrap "$target_port" --command="INSERT INTO plugin_migration_ledger SELECT * FROM public.preflight_kept; DROP TABLE public.preflight_kept"

api "$target_port" preflight >/dev/null
printf 'the PostgreSQL backup, restore and preflight test passed\n'
