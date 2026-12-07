#!/usr/bin/env bash
# Restores a custom-format dump of the platform database onto a clean,
# provisioned install (docs/operations/backup-restore.md, #338).
#
# Usage: restore-backup.sh DUMP
#
# Connects with the libpq variables (PGHOST, PGPORT, PGDATABASE, PGUSER,
# PGPASSWORD) as the bootstrap superuser. PGDATABASE defaults to platform.
#
# No code the backup holds ever runs as a superuser. A plugin migration
# runs as platform_migrator and can leave functions behind that creating
# an object, loading a row or checking a constraint runs: a CHECK, a
# domain's check, an aggregate's initial value, a partition bound, a cast
# a foreign key uses. So the superuser restores nothing itself. It only
# makes a temporary role, platform_restore, and drops it at the end. That
# role logs in as itself and restores everything: it is not a superuser,
# bypasses row-level security so it can load every workspace's rows, and
# is a member of platform_migrator so it may create and own its objects.
# Code the backup runs gets those rights and nothing more, which
# platform_migrator already has. A superuser that only switched to it
# with SET ROLE could be switched back.
#
# While the restore runs, the database belongs to the bootstrap role, so
# backed-up code cannot change the database's settings (its search_path,
# say) for the superuser sessions that follow; platform_restore is given
# CREATE on it instead. The role expires after RESTORE_HOURS (12) hours,
# in case its cleanup cannot run, and preflight refuses a server where it
# is left. Its password never reaches the server's log or a command line.
#
# Only what platform_migrator owns is restored, with the pgcrypto
# extension and casts. The extension guard, roles and anything else a
# superuser owns come from provisioning, never from the backup.
#
# A restore that fails part way leaves a partial database: drop it,
# provision a new one and run this again.
set -Eeuo pipefail

if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
  echo "usage: restore-backup.sh DUMP" >&2
  exit 2
fi
dump=$1
loader=platform_restore
owner=platform_migrator
database="${PGDATABASE:-platform}"
hours="${RESTORE_HOURS:-12}"
case "$hours" in '' | *[!0-9]*) echo "RESTORE_HOURS must be a whole number" >&2; exit 2 ;; esac

# The bootstrap role's sessions: settings a database or role could carry
# are overridden by the client's, and nothing is logged.
superuser() {
  PGOPTIONS="-c search_path=pg_catalog -c default_transaction_read_only=off -c statement_timeout=0 -c lock_timeout=0 -c log_statement=none -c log_min_duration_statement=-1" \
    psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 --dbname="$database" \
    --set=loader="$loader" --set=owner="$owner" --set=database="$database" "$@"
}

bootstrap=$(superuser --tuples-only --no-align --command='SELECT current_user')
if [ "$(superuser --tuples-only --no-align --command="SELECT rolsuper FROM pg_catalog.pg_roles WHERE rolname OPERATOR(pg_catalog.=) current_user")" != t ]; then
  echo "restore-backup.sh must connect as the bootstrap superuser" >&2
  exit 2
fi
if [ "$(superuser --tuples-only --no-align --command="SELECT count(*) FROM pg_catalog.pg_roles WHERE rolname OPERATOR(pg_catalog.=) '$loader'")" != 0 ]; then
  echo "$loader already exists: an earlier restore did not finish; drop it and start from a clean install" >&2
  exit 1
fi

work=$(mktemp -d)
cleanup() {
  status=$?
  trap - EXIT
  superuser --set=bootstrap="$bootstrap" <<'SQL' >/dev/null || status=1
SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname OPERATOR(pg_catalog.=) :'loader') AS loader_exists \gset
\if :loader_exists
ALTER ROLE :"loader" NOLOGIN;
SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity
  WHERE usename OPERATOR(pg_catalog.=) :'loader';
REASSIGN OWNED BY :"loader" TO :"owner";
DROP OWNED BY :"loader";
DROP ROLE :"loader";
\endif
ALTER DATABASE :"database" OWNER TO :"owner";
SQL
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

# The table of contents, keeping what platform_migrator owns, pgcrypto
# and casts (which have no owner; making one needs to own its types).
pg_restore --list "$dump" > "$work/contents"
awk -v owner="$owner" '
  /^;/ || NF == 0 { next }
  $4 == "EXTENSION" && $5 == "-" && $6 == "pgcrypto" { print; next }
  $4 == "COMMENT" && $6 == "EXTENSION" && $7 == "pgcrypto" { print; next }
  $4 == "CAST" && $5 == "-" { print; next }
  $4 == "EVENT" { skipped++; next }
  $NF == owner { print; next }
  { skipped++ }
  END { if (skipped) printf "%d entries not owned by %s were left out\n", skipped, owner > "/dev/stderr" }
' "$work/contents" > "$work/restore.list"

# Nothing may change the database's settings while backed-up code runs;
# there must be none to start with, as on a clean install.
settings() {
  superuser --tuples-only --no-align <<'SQL'
SELECT count(*) FROM pg_catalog.pg_db_role_setting
WHERE setdatabase OPERATOR(pg_catalog.=) (SELECT oid FROM pg_catalog.pg_database WHERE datname OPERATOR(pg_catalog.=) :'database');
SQL
}
if [ "$(settings)" != 0 ]; then
  echo "the database has settings of its own (ALTER DATABASE ... SET): restore onto a clean install" >&2
  exit 1
fi

password=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
until=$(date -u -d "+$hours hours" '+%Y-%m-%d %H:%M:%S+00')
RESTORE_PASSWORD="$password" superuser --set=until="$until" --set=bootstrap="$bootstrap" <<'SQL' >/dev/null
SET pg_stat_statements.track_utility = off;
\getenv password RESTORE_PASSWORD
CREATE ROLE :"loader" LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION BYPASSRLS
  CONNECTION LIMIT 1 PASSWORD :'password' VALID UNTIL :'until' IN ROLE :"owner";
ALTER DATABASE :"database" OWNER TO :"bootstrap";
GRANT CREATE, CONNECT, TEMPORARY ON DATABASE :"database" TO :"loader";
SQL

as_loader() {
  PGUSER="$loader" PGPASSWORD="$password" PGOPTIONS="-c search_path=pg_catalog" \
    pg_restore --exit-on-error --single-transaction --use-list="$work/restore.list" \
    --dbname="$database" "$@" "$dump"
}
as_loader --clean --if-exists --section=pre-data
as_loader --section=data
as_loader --section=post-data

if [ "$(settings)" != 0 ]; then
  echo "the backup changed the database's settings while it was restored: drop the database and do not use this backup" >&2
  exit 1
fi
echo "restored $dump"
