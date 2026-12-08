#!/usr/bin/env sh
set -eu

export LC_ALL=C

: "${PGHOST?PGHOST is required}"
: "${PGDATABASE:?PGDATABASE is required}"
: "${PGUSER:?PGUSER is required}"
: "${PGPASSWORD?PGPASSWORD is required}"

workspace="${PLATFORM_MIGRATIONS_ROOT:-/workspace}"
enabled_plugins="${PLATFORM_ENABLED_PLUGINS-contacts}"
ledger_tenant="00000000-0000-0000-0000-000000000000"
# A file of PLUGIN_ID/MIGRATION_ID lines: only those migrations run. The
# restore uses it to migrate a reference database as far as a backup was
# (restore-backup.sh). For the platform and each plugin they must be its
# first migrations, in order: one that skips a migration and runs a later
# one is refused.
only="${PLATFORM_MIGRATIONS_ONLY:-}"
stopped_plugin=""
# The extension check ships with this script, never with the migrations it
# reads, so a migrations root cannot bring its own.
script_directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
extension_check="$script_directory/check-plugin-migration.awk"

fail() {
  printf 'migration error: %s\n' "$*" >&2
  exit 1
}

sql() {
  psql --no-psqlrc --set=ON_ERROR_STOP=1 --tuples-only --no-align "$@"
}

# apply_migration SOURCE PLUGIN_ID FILE. SOURCE is `core` only for the
# platform's own migrations, from the directory this script names below,
# and `plugin` for every enabled plugin's: whether a migration is checked
# never depends on what a plugin's manifest says.
apply_migration() {
  migration_source_kind=$1
  plugin_id=$2
  migration_file=$3
  migration_id=$(basename "$migration_file")

  case "$plugin_id" in
    *[!a-z0-9.-]*|'') fail "invalid plugin id '$plugin_id'" ;;
  esac
  case "$migration_id" in
    *[!A-Za-z0-9._-]*|'') fail "invalid migration filename '$migration_id'" ;;
  esac

  if [ -n "$only" ]; then
    if ! grep -qxF -- "$plugin_id/$migration_id" "$only"; then
      stopped_plugin=$plugin_id
      return
    fi
    [ "$stopped_plugin" != "$plugin_id" ] ||
      fail "migration_gap: $plugin_id/$migration_id follows a migration of $plugin_id that is not listed"
  fi

  checksum=$(sha256sum "$migration_file" | awk '{print $1}')
  ledger_exists=$(sql --command="SELECT to_regclass('public.plugin_migration_ledger') IS NOT NULL")
  recorded_checksum=""
  if [ "$ledger_exists" = "t" ]; then
    recorded_checksum=$(sql --command="SELECT checksum FROM public.plugin_migration_ledger WHERE tenant_id = '$ledger_tenant' AND plugin_id = '$plugin_id' AND migration_id = '$migration_id'")
  fi

  if [ -n "$recorded_checksum" ]; then
    if [ "$recorded_checksum" = "$checksum" ]; then
      printf 'migration already applied: %s/%s\n' "$plugin_id" "$migration_id"
      return
    fi
    fail "checksum drift for $plugin_id/$migration_id (recorded $recorded_checksum, found $checksum); restore the applied migration and add a new file"
  fi

  # Only the bootstrap superuser may create, alter or drop extensions: the
  # database refuses everyone else (the event trigger in
  # init/010_roles.sql.tmpl), so a plugin can never install database code
  # (#337). A plugin migration is also read first, so one naming an extension
  # statement, transaction control or LOAD is refused with its lines before
  # anything runs (check-plugin-migration.awk). It is then sent to the server
  # as one command string, not read by psql as a script, so it cannot hold a
  # psql meta-command.
  if [ "$migration_source_kind" != core ]; then
    if ! refused=$(awk -f "$extension_check" "$migration_file"); then
      [ -n "$refused" ] || fail "could not check $plugin_id/$migration_id"
      fail "plugin_migration_refused: $plugin_id/$migration_id holds statements a plugin migration may not:
$refused"
    fi
    # One command-line argument holds at most 128 KiB on Linux.
    size=$(wc -c < "$migration_file")
    [ "$size" -le 120000 ] || fail "plugin_migration_refused: $plugin_id/$migration_id is $size bytes; a plugin migration may be at most 120000 bytes, so split it into several files"
    # A leading comment keeps psql from reading the string as a
    # meta-command; psql sends the rest to the server unread.
    migration_source="--command=-- $plugin_id/$migration_id
$(cat "$migration_file")"
  else
    migration_source="--file=$migration_file"
  fi

  printf 'applying migration: %s/%s\n' "$plugin_id" "$migration_id"
  if ! sql --single-transaction \
    "$migration_source" \
    --command="INSERT INTO public.plugin_migration_ledger (tenant_id, plugin_id, migration_id, checksum) VALUES ('$ledger_tenant', '$plugin_id', '$migration_id', '$checksum')" \
    >/dev/null; then
    fail "failed to apply $plugin_id/$migration_id; the transaction was rolled back"
  fi
}

[ -f "$extension_check" ] || fail "extension check not found: $extension_check"

core_directory="$workspace/crates/platform-db/migrations"
[ -d "$core_directory" ] || fail "core migration directory not found: $core_directory"

found_core=false
for migration_file in "$core_directory"/*.sql; do
  [ -f "$migration_file" ] || continue
  found_core=true
  apply_migration core platform.core "$migration_file"
done
[ "$found_core" = true ] || fail "no core migrations found in $core_directory"

plugin_names=$(printf '%s' "$enabled_plugins" | tr ', ' '\n\n' | sed '/^$/d' | sort)
for plugin_name in $plugin_names; do
  case "$plugin_name" in
    *[!A-Za-z0-9._-]*|'') fail "invalid enabled plugin directory '$plugin_name'" ;;
  esac
  plugin_directory="$workspace/plugins/$plugin_name"
  manifest="$plugin_directory/plugin.toml"
  migration_directory="$plugin_directory/migrations"
  [ -f "$manifest" ] || fail "enabled plugin '$plugin_name' has no plugin.toml"
  [ -d "$migration_directory" ] || fail "enabled plugin '$plugin_name' has no migrations directory"

  plugin_id=$(awk -F '"' '/^id[[:space:]]*=[[:space:]]*"/ { print $2; exit }' "$manifest")
  [ -n "$plugin_id" ] || fail "enabled plugin '$plugin_name' has no manifest id"
  # The platform's own id is reserved: a plugin claiming it would share the
  # core migrations' ledger rows.
  [ "$plugin_id" != platform.core ] || fail "plugin_migration_refused: enabled plugin '$plugin_name' claims the reserved id platform.core"

  found_plugin_migration=false
  for migration_file in "$migration_directory"/*.sql; do
    [ -f "$migration_file" ] || continue
    found_plugin_migration=true
    apply_migration plugin "$plugin_id" "$migration_file"
  done
  [ "$found_plugin_migration" = true ] || fail "enabled plugin '$plugin_name' has no SQL migrations"
done

printf 'database migrations are current\n'
