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

# 1. Back up: the manifest, then a logical dump by the bootstrap role.
api "$source_port" backup-manifest > "$scratch/manifest.json"
pg_dump --host=127.0.0.1 --port="$source_port" --username=platform_bootstrap \
  --format=custom --file="$scratch/platform.dump" platform
row_counts "$source_port" > "$scratch/source-counts"

# 2. A clean install: roles provisioned, no migrations.
PLATFORM_LOCAL_POSTGRES_MIGRATE=0 PLATFORM_LOCAL_POSTGRES_ROOT="$target_root" \
  PLATFORM_LOCAL_POSTGRES_PORT="$target_port" bash scripts/local-postgres.sh start >/dev/null 2>&1
expect_finding "$target_port" preflight.schema_missing

# 3. Refuse a backup this install cannot take, before restoring anything.
sed 's/"schema":"[^"]*"/"schema":"9999_future.sql"/' "$scratch/manifest.json" > "$scratch/newer.json"
sed 's/"backend":"postgres"/"backend":"sqlite"/' "$scratch/manifest.json" > "$scratch/sqlite.json"
for refused in newer:restore.schema_newer sqlite:restore.backend_mismatch; do
  status=0
  output=$(api "$target_port" restore-check "$scratch/${refused%%:*}.json") || status=$?
  [[ $status -eq 1 && "$output" == *"\"code\":\"${refused#*:}\""* ]] ||
    { printf 'restore-check did not refuse with %s:\n%s\n' "${refused#*:}" "$output" >&2; exit 1; }
done
api "$target_port" restore-check "$scratch/manifest.json" >/dev/null

# 4. Restore, provision again, migrate to this binary, check.
pg_restore --host=127.0.0.1 --port="$target_port" --username=platform_bootstrap \
  --dbname=platform --clean --if-exists --exit-on-error --single-transaction \
  "$scratch/platform.dump"
provision "$target_port"
migrate "$target_port"
api "$target_port" preflight >/dev/null
row_counts "$target_port" > "$scratch/target-counts"
diff -u "$scratch/source-counts" "$scratch/target-counts"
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

api "$target_port" preflight >/dev/null
printf 'the PostgreSQL backup, restore and preflight test passed\n'
