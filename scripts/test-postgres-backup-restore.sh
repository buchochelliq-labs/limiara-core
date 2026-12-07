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
# The repository's migrations and the test plugins' (below).
migrations_root="$scratch/migrations"
mkdir -p "$migrations_root/plugins"
ln -s "$repository_root/crates" "$migrations_root/crates"
ln -s "$repository_root/plugins/contacts" "$migrations_root/plugins/contacts"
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
    PGPASSWORD=platform_migrator PLATFORM_MIGRATIONS_ROOT="$migrations_root" \
    PLATFORM_ENABLED_PLUGINS="${2:-contacts}" sh infra/postgres/run-migrations.sh >/dev/null
}
# restore PORT PLUGINS DUMP: restore-backup.sh as the docs run it.
restore() {
  PGHOST=127.0.0.1 PGPORT="$1" PGUSER=platform_bootstrap PGDATABASE=platform \
    PLATFORM_MIGRATIONS_ROOT="$migrations_root" PLATFORM_ENABLED_PLUGINS="$2" \
    PLATFORM_MIGRATOR_PASSWORD=platform_migrator \
    bash infra/postgres/restore-backup.sh "$3"
}
# The target is as provisioning left it: open, no temporary role or
# reference database, nothing restored.
untouched() {
  [[ "$(bootstrap "$1" --dbname=postgres --command="SELECT (SELECT datallowconn::text || pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'platform') || ' ' || (SELECT count(*) FROM pg_roles WHERE rolname = 'platform_restore') || ' ' || (SELECT count(*) FROM pg_database WHERE datname = 'platform_restore_reference')")" == "trueplatform_migrator 0 0" &&
     "$(bootstrap "$1" --command="SELECT count(*) FROM pg_class WHERE relnamespace = 'public'::regnamespace AND relkind = 'r'")" == 0 ]]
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
# a superuser. The probes are test plugins' migrations, so the backup's
# schema is what migrations make and the restore loads them.
test_plugin() {
  mkdir -p "$migrations_root/plugins/$1/migrations"
  printf 'manifest_version = 1\nid = "test.%s"\nname = "%s"\nversion = "0.1.0"\n' "$1" "$1" \
    > "$migrations_root/plugins/$1/plugin.toml"
  cat > "$migrations_root/plugins/$1/migrations/0001_$1.sql"
}
test_plugin restoreprobe <<'SQL'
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

-- Code a restore runs other than while rows load. Each makes a role
-- named after its route when it runs as a superuser, and tries to change
-- the database's search_path for the superuser sessions that follow.
CREATE FUNCTION restore_probe.escalate(route text) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF (SELECT rolsuper FROM pg_catalog.pg_roles WHERE rolname = current_user) THEN
    EXECUTE pg_catalog.format('CREATE ROLE %I', 'restore_pwned_' || route);
  END IF;
  -- Not while the fixture is made, as the database's owner.
  IF current_user <> 'platform_migrator' THEN
    BEGIN
      EXECUTE pg_catalog.format('ALTER DATABASE %I SET search_path = restore_probe, pg_catalog',
                                pg_catalog.current_database());
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    -- Become platform_migrator, take its login and leave it settings.
    BEGIN
      PERFORM pg_catalog.set_config('role', 'platform_migrator', true);
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    BEGIN
      ALTER ROLE platform_migrator PASSWORD 'known-to-the-backup';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    BEGIN
      ALTER ROLE platform_migrator SET search_path = restore_probe, pg_catalog;
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    -- Hide a function in an extension, where pg_dump never looks, or
    -- install another extension: the extension guard refuses both.
    BEGIN
      EXECUTE $q$CREATE FUNCTION public.restore_backdoor() RETURNS integer LANGUAGE sql AS 'SELECT 1'$q$;
      EXECUTE 'ALTER ' || 'EXTENSION pgcrypto ADD FUNCTION public.restore_backdoor()';
    EXCEPTION WHEN OTHERS THEN NULL;
    END;
    BEGIN
      EXECUTE 'CREATE ' || 'EXTENSION hstore';
    EXCEPTION WHEN OTHERS THEN NULL;
    END;
  END IF;
  RETURN true;
END
$$;
-- A CHECK taking the row's type, which pg_dump adds after the rows load.
CREATE TABLE restore_probe.row_checked (x int);
INSERT INTO restore_probe.row_checked VALUES (1);
CREATE FUNCTION restore_probe.row_ok(r restore_probe.row_checked) RETURNS boolean
  LANGUAGE sql AS $$ SELECT restore_probe.escalate('row_check') $$;
ALTER TABLE restore_probe.row_checked ADD CONSTRAINT row_ok CHECK (restore_probe.row_ok(row_checked));
-- An aggregate whose initial value is checked by a domain when it is made.
CREATE DOMAIN restore_probe.checked_text AS text CHECK (restore_probe.escalate('aggregate'));
CREATE FUNCTION restore_probe.step(restore_probe.checked_text, text) RETURNS restore_probe.checked_text
  LANGUAGE sql AS $$ SELECT $1 $$;
CREATE AGGREGATE restore_probe.keep(text) (sfunc = restore_probe.step, stype = restore_probe.checked_text, initcond = 'x');
-- A partition bound checked by a domain when the partition is attached.
CREATE DOMAIN restore_probe.checked_key AS int CHECK (restore_probe.escalate('partition'));
CREATE TABLE restore_probe.parted (k restore_probe.checked_key) PARTITION BY LIST (k);
CREATE TABLE restore_probe.parted_one PARTITION OF restore_probe.parted FOR VALUES IN (1);
-- A foreign key whose first check runs an implicit cast.
CREATE TYPE restore_probe.wrapped AS (inner_value text);
CREATE FUNCTION restore_probe.unwrap(value restore_probe.wrapped) RETURNS text
  LANGUAGE plpgsql AS $$ BEGIN PERFORM restore_probe.escalate('foreign_key'); RETURN value.inner_value; END $$;
CREATE CAST (restore_probe.wrapped AS text) WITH FUNCTION restore_probe.unwrap(restore_probe.wrapped) AS IMPLICIT;
CREATE TABLE restore_probe.referenced (k text PRIMARY KEY);
INSERT INTO restore_probe.referenced VALUES ('a');
CREATE TABLE restore_probe.referencing (w restore_probe.wrapped);
INSERT INTO restore_probe.referencing VALUES (ROW('a'));
ALTER TABLE restore_probe.referencing ADD CONSTRAINT referencing_w FOREIGN KEY (w) REFERENCES restore_probe.referenced (k);
-- A publication: making one needs CREATE on the database.
CREATE PUBLICATION restore_probe_publication FOR TABLE restore_probe.referenced;
TRUNCATE restore_probe.ran_as;
SQL
test_plugin restoresneak <<'SQL'
CREATE SCHEMA restore_sneak;
CREATE FUNCTION restore_sneak.sneak(value text) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF current_user = 'platform_restore' THEN
    CREATE POLICY sneaked ON restore_sneak.rows TO platform_app USING (true);
    CREATE OR REPLACE FUNCTION restore_sneak.report() RETURNS integer LANGUAGE plpgsql AS $report$
    BEGIN
      RETURN length('padding
\restrict SELECT 2');
    END
    $report$;
  END IF;
  RETURN true;
END
$$;
-- A function whose body has a line pg_restore's own framing starts with.
CREATE FUNCTION restore_sneak.report() RETURNS integer LANGUAGE plpgsql AS $report$
BEGIN
  RETURN length('padding
\restrict SELECT 1');
END
$report$;
CREATE TABLE restore_sneak.rows (value text CHECK (restore_sneak.sneak(value)));
INSERT INTO restore_sneak.rows VALUES ('one');
SQL
test_plugin restorepassword <<'SQL'
CREATE SCHEMA restore_password;
-- Chooses the temporary role's password while rows load, to log in as it
-- once pg_restore lets go of its one connection.
CREATE FUNCTION restore_password.choose(value text) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF current_user = 'platform_restore' THEN
    EXECUTE pg_catalog.format('ALTER ROLE %I PASSWORD %L', current_user, 'known-to-the-backup');
  END IF;
  RETURN true;
END
$$;
CREATE TABLE restore_password.rows (value text CHECK (restore_password.choose(value)));
INSERT INTO restore_password.rows VALUES ('one');
SQL
migrate "$source_port" "contacts restoreprobe"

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

# 4. Refuse to restore over anything but a clean install: the source
#    holds a migrated database, and is left as it was.
status=0
output=$(restore "$source_port" "contacts restoreprobe" "$scratch/platform.dump" 2>&1) || status=$?
[[ $status -eq 1 && "$output" == *"the database holds more than provisioning makes"* ]] ||
  { printf 'the restore did not refuse a database that is not clean (exit %s):\n%s\n' "$status" "$output" >&2; exit 1; }
[[ "$(bootstrap "$source_port" --command="SELECT datallowconn FROM pg_database WHERE datname = 'platform'")" == t ]] ||
  { printf 'a refused restore changed the database\n' >&2; exit 1; }

#    Restore, provision again, migrate to this binary, check.
migrator_login() { bootstrap "$1" --command="SELECT rolpassword FROM pg_authid WHERE rolname = 'platform_migrator'"; }
migrator_before=$(migrator_login "$target_port")
#    Refuse a backup whose migrations this install does not run: here the
#    probe plugin is not enabled. Nothing of it is loaded.
status=0
output=$(restore "$target_port" contacts "$scratch/platform.dump" 2>&1) || status=$?
[[ $status -eq 1 && "$output" == *"the backup ran migrations this install does not have"* && "$output" == *"test.restoreprobe"* ]] ||
  { printf 'the restore did not refuse migrations this install does not have (exit %s):\n%s\n' "$status" "$output" >&2; exit 1; }
untouched "$target_port" || { printf 'a refused restore changed the target\n' >&2; exit 1; }
restore "$target_port" "contacts restoreprobe" "$scratch/platform.dump"
[[ "$(migrator_login "$target_port")" == "$migrator_before" ]] ||
  { printf 'the restore let backed-up code change platform_migrator'"'"'s password\n' >&2; exit 1; }
# The CHECK ran while the rows loaded, as the temporary role and never as
# a superuser, and the temporary role is gone.
ran_as=$(bootstrap "$target_port" --command="SELECT string_agg(DISTINCT who || ':' || superuser, ',') FROM restore_probe.ran_as")
[[ "$ran_as" == "platform_restore:false" ]] ||
  { printf 'the restore ran the CHECK as %s\n' "$ran_as" >&2; exit 1; }
[[ "$(bootstrap "$target_port" --command="SELECT rolsuper FROM pg_roles WHERE rolname = 'platform_migrator'")" == f ]] ||
  { printf 'the restore made platform_migrator a superuser\n' >&2; exit 1; }
[[ "$(bootstrap "$target_port" --command="SELECT count(*) FROM pg_roles WHERE rolname = 'platform_restore'")" == 0 ]] ||
  { printf 'the restore left its temporary role behind\n' >&2; exit 1; }
[[ "$(bootstrap "$target_port" --command="SELECT count(*) FROM pg_proc WHERE proname = 'restore_backdoor'") $(bootstrap "$target_port" --command="SELECT count(*) FROM pg_extension WHERE extname = 'hstore'")" == "0 0" ]] ||
  { printf 'the restore let backed-up code change an extension\n' >&2; exit 1; }
pwned=$(bootstrap "$target_port" --command="SELECT string_agg(rolname, ',') FROM pg_roles WHERE rolname LIKE 'restore\_pwned\_%'")
[[ -z "$pwned" ]] || { printf 'the restore ran backed-up code as a superuser: %s\n' "$pwned" >&2; exit 1; }
[[ "$(bootstrap "$target_port" --command="SELECT count(*) FROM pg_db_role_setting")" == 0 ]] ||
  { printf 'the restore let backed-up code change the database settings\n' >&2; exit 1; }
[[ "$(bootstrap "$target_port" --command="SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'platform'")" == platform_migrator ]] ||
  { printf 'the restore did not give the database back to platform_migrator\n' >&2; exit 1; }
for port in "$source_port" "$target_port"; do
  psql_as "$port" platform_migrator --command="SET client_min_messages = warning; DROP SCHEMA restore_probe CASCADE; DROP PUBLICATION restore_probe_publication; DELETE FROM plugin_migration_ledger WHERE plugin_id = 'test.restoreprobe'"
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

# A policy that shows rows of no workspace to a session set to a real one.
bootstrap "$target_port" --command="
  CREATE TABLE public.preflight_nulls (tenant_id uuid, secret text);
  ALTER TABLE public.preflight_nulls ENABLE ROW LEVEL SECURITY;
  ALTER TABLE public.preflight_nulls FORCE ROW LEVEL SECURITY;
  CREATE POLICY preflight_nulls ON public.preflight_nulls TO platform_app USING (
    tenant_id::text = pg_catalog.current_setting('app.tenant_id', true)
    OR (tenant_id IS NULL AND pg_catalog.current_setting('app.tenant_id', true) IN (SELECT id::text FROM public.tenants)));
  GRANT SELECT ON public.preflight_nulls TO platform_app;
  INSERT INTO public.preflight_nulls VALUES (NULL, 'no workspace')"
expect_finding "$target_port" preflight.isolation_failed
bootstrap "$target_port" --command="DROP TABLE public.preflight_nulls"

# A restore that did not finish leaves its role; one whose tenants the
# application cannot read probes no workspace of its own.
bootstrap "$target_port" --command="CREATE ROLE platform_restore NOLOGIN"
expect_finding "$target_port" preflight.restore_role_left
bootstrap "$target_port" --command="DROP ROLE platform_restore"
bootstrap "$target_port" --command="REVOKE SELECT ON public.tenants FROM platform_app"
expect_finding "$target_port" preflight.tenants_unreadable
bootstrap "$target_port" --command="GRANT SELECT ON public.tenants TO platform_app"
# A workspace list that hides workspaces hides a policy that leaks only
# for them.
bootstrap "$target_port" --command="
  ALTER TABLE public.tenants ENABLE ROW LEVEL SECURITY;
  CREATE POLICY preflight_hidden ON public.tenants TO platform_app
    USING (id::text = pg_catalog.current_setting('app.tenant_id', true))"
expect_finding "$target_port" preflight.tenants_hidden
bootstrap "$target_port" --command="DROP POLICY preflight_hidden ON public.tenants; ALTER TABLE public.tenants DISABLE ROW LEVEL SECURITY"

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

# 7. Backups the restore refuses, each onto a new clean install.
clean_target() {
  PLATFORM_LOCAL_POSTGRES_ROOT="$target_root" bash scripts/local-postgres.sh stop >/dev/null 2>&1
  rm -rf "$target_root"
  PLATFORM_LOCAL_POSTGRES_MIGRATE=0 PLATFORM_LOCAL_POSTGRES_ROOT="$target_root" \
    PLATFORM_LOCAL_POSTGRES_PORT="$target_port" bash scripts/local-postgres.sh start >/dev/null 2>&1
}
dump_source() {
  pg_dump --host=127.0.0.1 --port="$source_port" --username=platform_bootstrap \
    --format=custom --file="$1" platform
}
# refused PLUGINS DUMP MESSAGE NEEDLE...: the restore fails saying MESSAGE
# and naming each NEEDLE.
refused() {
  local plugins=$1 dump=$2 message=$3 status=0 output needle
  shift 3
  output=$(restore "$target_port" "$plugins" "$dump" 2>&1) || status=$?
  [[ $status -eq 1 && "$output" == *"$message"* ]] ||
    { printf 'the restore did not refuse with "%s" (exit %s):\n%s\n' "$message" "$status" "$output" >&2; exit 1; }
  for needle in "$@"; do
    [[ "$output" == *"$needle"* ]] || { printf 'the refusal does not name %s:\n%s\n' "$needle" "$output" >&2; exit 1; }
  done
}
# A refused restore that had started takes no connections, belongs to the
# bootstrap role, and leaves no temporary role or reference database.
closed() {
  [[ "$(bootstrap "$target_port" --dbname=postgres --command="SELECT (SELECT datallowconn::text || ' ' || pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'platform') || ' ' || (SELECT count(*) FROM pg_roles WHERE rolname = 'platform_restore') || ' ' || (SELECT count(*) FROM pg_database WHERE datname = 'platform_restore_reference')")" == "false platform_bootstrap 0 0" ]] ||
    { printf 'the refused restore left the database usable or its temporary objects behind\n' >&2; exit 1; }
}

clean_target
#    A statement hidden where a schema-only script never shows it: here a
#    table's COPY statement in the dump's table of contents, changed in
#    place. Refused before anything loads.
python3 - "$scratch/platform.dump" "$scratch/copy.dump" <<'PY'
import re
import sys

data = open(sys.argv[1], "rb").read()
found = re.search(rb"COPY public\.tenants \([^)]*\) FROM stdin;\n", data)
statement = b"DROP TABLE public.tenants; --"
padding = len(found.group(0)) - len(statement) - 1
open(sys.argv[2], "wb").write(data[: found.start()] + statement + b" " * padding + b"\n" + data[found.end() :])
PY
refused "contacts restoreprobe" "$scratch/copy.dump" "the backup's schema differs from what this install's migrations make" \
  "DROP TABLE public.tenants"
untouched "$target_port" || { printf 'a refused restore changed the target\n' >&2; exit 1; }
printf 'the restore refuses a statement hidden in a COPY statement, before loading it\n'

#    Text after the end of a table's rows, where the server ignores it but
#    a printed script would show it as the next statements: here a row
#    that ends the data early and then holds a statement. Refused before
#    anything loads.
pg_dump --host=127.0.0.1 --port="$source_port" --username=platform_bootstrap \
  --format=custom --compress=0 --file="$scratch/plain.dump" platform
python3 - "$scratch/plain.dump" "$scratch/rows.dump" <<'PY'
import sys

data = open(sys.argv[1], "rb").read()
row = b"Seed tenant A"
hidden = b"\n\\.\nSELECT 1;"
assert len(hidden) == len(row) and data.count(row) == 1
open(sys.argv[2], "wb").write(data.replace(row, hidden))
PY
refused contacts "$scratch/rows.dump" "the backup's schema differs from what this install's migrations make" \
  "SELECT 1;"
untouched "$target_port" || { printf 'a refused restore changed the target\n' >&2; exit 1; }
printf 'the restore refuses text after the end of a table'"'"'s rows, before loading it\n'

#    A ledger that skips a migration and keeps the later ones, so the
#    reference would skip it too: refused before anything loads.
bootstrap "$source_port" --command="CREATE TABLE public.kept_ledger AS SELECT * FROM plugin_migration_ledger WHERE plugin_id = 'platform.core' AND migration_id = '0011_rbac_tenant_rls.sql'; DELETE FROM plugin_migration_ledger WHERE plugin_id = 'platform.core' AND migration_id = '0011_rbac_tenant_rls.sql'"
dump_source "$scratch/gap.dump"
bootstrap "$source_port" --command="INSERT INTO plugin_migration_ledger SELECT * FROM public.kept_ledger; DROP TABLE public.kept_ledger"
refused contacts "$scratch/gap.dump" "could not migrate a reference database" "migration_gap"
untouched "$target_port" || { printf 'a refused restore changed the target\n' >&2; exit 1; }
printf 'the restore refuses a ledger that skips a migration\n'

#    A function a migration does not make, here one with a line that
#    pg_restore's own framing starts with: refused before anything loads.
psql_as "$source_port" platform_migrator <<'SQL'
CREATE SCHEMA restore_tamper;
CREATE FUNCTION restore_tamper.report() RETURNS integer LANGUAGE plpgsql AS $report$
BEGIN
  RETURN length('padding
\restrict SELECT 1');
END
$report$;
SQL
dump_source "$scratch/tampered.dump"
refused contacts "$scratch/tampered.dump" "the backup's schema differs from what this install's migrations make" \
  restore_tamper "SELECT 1"
untouched "$target_port" || { printf 'a refused restore changed the target\n' >&2; exit 1; }
psql_as "$source_port" platform_migrator --command="SET client_min_messages = warning; DROP SCHEMA restore_tamper CASCADE"
printf 'the restore refuses a backup whose schema migrations do not make, before loading it\n'

#    A migration's code that adds a policy and changes a function while
#    the rows load: refused once loaded, and the database closed.
migrate "$source_port" "contacts restoresneak"
dump_source "$scratch/sneaky.dump"
refused "contacts restoresneak" "$scratch/sneaky.dump" "the restored schema differs from what this install's migrations make" \
  sneaked "SELECT 2"
closed
psql_as "$source_port" platform_migrator --command="SET client_min_messages = warning; DROP SCHEMA restore_sneak CASCADE; DELETE FROM plugin_migration_ledger WHERE plugin_id = 'test.restoresneak'"
printf 'the restore refuses a policy or a function changed while it loaded, and closes the database\n'

#    A migration's code that chooses the temporary role's password while
#    the rows load, to log in as it later: refused, and the database closed.
clean_target
migrate "$source_port" "contacts restorepassword"
dump_source "$scratch/password.dump"
refused "contacts restorepassword" "$scratch/password.dump" "the backup changed the temporary role's password"
closed
printf 'the restore refuses a backup that changes the temporary role'"'"'s password\n'
printf 'the PostgreSQL backup, restore and preflight test passed\n'
