#!/usr/bin/env bash
# Restores a custom-format dump of the platform database onto a clean,
# provisioned install (docs/operations/backup-restore.md, #338).
#
# Usage: restore-backup.sh DUMP
#
# Connects with the libpq variables (PGHOST, PGPORT, PGDATABASE, PGUSER,
# PGPASSWORD) as the bootstrap superuser.
#
# No code the backup holds ever runs as a superuser. A plugin migration
# runs as platform_migrator and can leave functions behind that a CHECK
# constraint, a domain or a generated column calls, and loading the rows
# runs them. So the restore is split in three:
#
# 1. The objects (schemas, tables, functions, policies' tables), created
#    by the bootstrap role. Creating them runs none of their code.
# 2. The rows, loaded by a temporary role, platform_restore, that logs in
#    as itself: it is not a superuser, bypasses row-level security so it
#    can load every workspace's rows, and is a member of platform_migrator
#    so it may write to its tables. Code the rows run gets those rights
#    and nothing more, which platform_migrator already has. A role that
#    only switched to it with SET ROLE could switch back.
# 3. Indexes, constraints, triggers and policies, by the bootstrap role.
#    PostgreSQL builds indexes and checks foreign keys as the table's
#    owner, not as the role that asked.
#
# Only what platform_migrator owns is restored, and the pgcrypto
# extension. The extension guard, roles and anything else a superuser
# owns come from provisioning, never from the backup.
#
# The temporary role is dropped at the end, whatever happened. A restore
# that fails part way leaves a partial database: drop it, provision a new
# one and run this again.
set -Eeuo pipefail

if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
  echo "usage: restore-backup.sh DUMP" >&2
  exit 2
fi
dump=$1
loader=platform_restore
owner=platform_migrator

work=$(mktemp -d)
cleanup() {
  status=$?
  trap - EXIT
  psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 --set=loader="$loader" --set=owner="$owner" <<'SQL' >/dev/null || status=1
SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = :'loader') AS loader_exists \gset
\if :loader_exists
REASSIGN OWNED BY :"loader" TO :"owner";
DROP OWNED BY :"loader";
DROP ROLE :"loader";
\endif
SQL
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

# The table of contents, keeping what platform_migrator owns and pgcrypto.
pg_restore --list "$dump" > "$work/contents"
awk -v owner="$owner" '
  /^;/ || NF == 0 { next }
  $4 == "EXTENSION" && $5 == "-" && $6 == "pgcrypto" { print; next }
  $4 == "COMMENT" && $6 == "EXTENSION" && $7 == "pgcrypto" { print; next }
  $4 == "EVENT" { skipped++; next }
  $NF == owner { print; next }
  { skipped++ }
  END { if (skipped) printf "%d entries not owned by %s were left out\n", skipped, owner > "/dev/stderr" }
' "$work/contents" > "$work/restore.list"

password=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 \
  --set=loader="$loader" --set=owner="$owner" --set=password="$password" <<'SQL' >/dev/null
SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = :'loader') AS loader_exists \gset
\if :loader_exists
\echo 'platform_restore already exists: an earlier restore did not finish; drop it and start from a clean install'
SELECT 1/0;
\endif
CREATE ROLE :"loader" LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION BYPASSRLS
  CONNECTION LIMIT 1 PASSWORD :'password' IN ROLE :"owner";
SQL

database="${PGDATABASE:-platform}"
pg_restore --exit-on-error --single-transaction --clean --if-exists \
  --use-list="$work/restore.list" --section=pre-data "$dump" --dbname="$database"
PGUSER="$loader" PGPASSWORD="$password" \
  pg_restore --exit-on-error --single-transaction \
  --use-list="$work/restore.list" --section=data "$dump" --dbname="$database"
pg_restore --exit-on-error --single-transaction \
  --use-list="$work/restore.list" --section=post-data "$dump" --dbname="$database"
echo "restored $dump"
