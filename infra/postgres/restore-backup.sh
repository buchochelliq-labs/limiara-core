#!/usr/bin/env bash
# Restores a custom-format dump of the platform database onto a clean,
# provisioned install (docs/operations/backup-restore.md, #338).
#
# Usage: restore-backup.sh DUMP
#
# Connects with the libpq variables (PGHOST, PGPORT, PGDATABASE, PGUSER,
# PGPASSWORD) as the bootstrap superuser. PGDATABASE defaults to platform.
#
# No code the backup holds runs as a superuser or as platform_migrator. A
# plugin migration runs as platform_migrator and can leave functions
# behind that creating an object, loading a row or checking a constraint
# runs: a CHECK, a domain's check, an aggregate's initial value, a
# partition bound, a cast a foreign key uses. So the superuser restores
# nothing itself. It makes a temporary role, platform_restore, that logs in
# as itself and restores everything with --no-owner: it is not a superuser
# and is no member of platform_migrator, so it owns what it restores and
# code the backup runs gets its rights only. It bypasses row-level
# security so it can load every workspace's rows. At the end the superuser
# hands everything it owns to platform_migrator, drops it, and checks that
# the restored schema is the backup's, so nothing the backup ran while it
# loaded (a policy, a grant, an object) is left behind.
#
# What provisioning made platform_migrator own here, the public schema,
# is platform_restore's while it restores, so it may create objects in it.
#
# platform_restore logs in only while a section restores, with a new
# password each time, and a backup that changes its password gains
# nothing. It is a member of platform_migrator, without SET, only to apply
# the backup's default privileges, before it owns anything and runs no
# code. While the restore runs, the database belongs to the bootstrap
# role, so backed-up code cannot change the database's settings for the
# superuser sessions that follow, and no role the platform uses may carry
# settings of its own. The role expires after RESTORE_HOURS (12) hours,
# in case its cleanup cannot run, and preflight refuses a server where it
# is left. Its password never reaches the server's log or a command line.
#
# Only what platform_migrator owns is restored, with the pgcrypto
# extension and casts. The extension guard, roles and anything else a
# superuser owns come from provisioning, never from the backup. The dump
# itself must be one this platform's backup made: its statements run as
# written, which is why `api restore-check` compares it with the backup's
# manifest first.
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
options="-c role=none -c search_path=pg_catalog -c default_transaction_read_only=off -c statement_timeout=0 -c lock_timeout=0 -c log_statement=none -c log_min_duration_statement=-1"
superuser() {
  PGOPTIONS="$options" psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 --dbname="$database" \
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
released=0
# Hands what platform_restore owns to platform_migrator, drops it and
# gives the database back.
release() {
  superuser <<'SQL' >/dev/null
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
  released=1
}
cleanup() {
  status=$?
  trap - EXIT
  if [ "$released" = 0 ]; then release || status=1; fi
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

# The table of contents, keeping what platform_migrator owns, pgcrypto
# and casts (which have no owner; making one needs to own its types).
# Default privileges are applied on their own, first.
# Writes the default privileges to DIR/defaults; VERBOSE says what was
# left out.
contents() {
  awk -v owner="$owner" -v defaults="$1/defaults" -v verbose="$2" '
    /^;/ || NF == 0 { next }
    $4 == "DEFAULT" && $5 == "ACL" { if ($NF == owner) print > defaults; else skipped++; next }
    $4 == "EXTENSION" && $5 == "-" && $6 == "pgcrypto" { print; next }
    $4 == "COMMENT" && $6 == "EXTENSION" && $7 == "pgcrypto" { print; next }
    $4 == "CAST" && $5 == "-" { print; next }
    $4 == "EVENT" { skipped++; next }
    $NF == owner { print; next }
    { skipped++ }
    END { if (skipped && verbose) printf "%d entries not owned by %s were left out\n", skipped, owner > "/dev/stderr" }
  '
}
pg_restore --list "$dump" | contents "$work" verbose > "$work/restore.list"
touch "$work/defaults"

# Nothing may change the settings of the database or of the platform's
# roles while backed-up code runs; there must be none to start with, as on
# a clean install.
settings() {
  superuser --tuples-only --no-align <<'SQL'
SELECT count(*) FROM pg_catalog.pg_db_role_setting
WHERE setdatabase OPERATOR(pg_catalog.=) (SELECT oid FROM pg_catalog.pg_database WHERE datname OPERATOR(pg_catalog.=) :'database')
   OR setrole OPERATOR(pg_catalog.=) ANY (SELECT oid FROM pg_catalog.pg_roles
        WHERE rolname OPERATOR(pg_catalog.=) ANY (ARRAY['platform_migrator', 'platform_app', 'platform_worker']::pg_catalog.name[]));
SQL
}
if [ "$(settings)" != 0 ]; then
  echo "the database or a platform role has settings of its own (ALTER DATABASE/ROLE ... SET): restore onto a clean install" >&2
  exit 1
fi

until=$(date -u -d "+$hours hours" '+%Y-%m-%d %H:%M:%S+00')
superuser --set=until="$until" --set=bootstrap="$bootstrap" <<'SQL' >/dev/null
CREATE ROLE :"loader" NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOINHERIT BYPASSRLS
  CONNECTION LIMIT 1 VALID UNTIL :'until';
ALTER DATABASE :"database" OWNER TO :"bootstrap";
GRANT CREATE, CONNECT, TEMPORARY ON DATABASE :"database" TO :"loader";
REASSIGN OWNED BY :"owner" TO :"loader";
SQL

# Lets platform_restore log in, with a new password, for one pg_restore.
password=
open_loader() {
  password=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
  RESTORE_PASSWORD="$password" superuser "$@" <<'SQL' >/dev/null
SET pg_stat_statements.track_utility = off;
\getenv password RESTORE_PASSWORD
ALTER ROLE :"loader" RESET ALL;
ALTER ROLE :"loader" LOGIN PASSWORD :'password';
SQL
}
close_loader() {
  superuser <<'SQL' >/dev/null
ALTER ROLE :"loader" NOLOGIN;
SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity
  WHERE usename OPERATOR(pg_catalog.=) :'loader';
SQL
}
as_loader() {
  local list=$1
  shift
  open_loader
  PGUSER="$loader" PGPASSWORD="$password" PGOPTIONS="-c role=none -c search_path=pg_catalog" \
    pg_restore --exit-on-error --single-transaction --use-list="$list" \
    --no-owner --dbname="$database" "$@" "$dump"
  close_loader
}

# Default privileges for platform_migrator need its privileges, not its
# identity: a membership without SET, while the database holds nothing of
# the backup's and so nothing can run.
if [ -s "$work/defaults" ]; then
  superuser --command="GRANT \"$owner\" TO \"$loader\" WITH INHERIT TRUE, SET FALSE" >/dev/null
  as_loader "$work/defaults"
  superuser --command="REVOKE \"$owner\" FROM \"$loader\"" >/dev/null
fi
as_loader "$work/restore.list" --clean --if-exists --section=pre-data
as_loader "$work/restore.list" --section=data
as_loader "$work/restore.list" --section=post-data
release

if [ "$(settings)" != 0 ]; then
  echo "the backup changed the settings of the database or a platform role while it was restored: drop the database and do not use this backup" >&2
  exit 1
fi

# The restored schema must be the backup's: what the backup ran while it
# loaded may not have added a policy, a grant or an object.
schema() {
  pg_restore --list "$1" | contents "$work/$2" "" > "$work/$2.list"
  touch "$work/$2/defaults"
  cat "$work/$2/defaults" >> "$work/$2.list"
  pg_restore --schema-only --use-list="$work/$2.list" --file=- "$1" | grep -v '^\\\(un\)\?restrict '
}
mkdir "$work/expected" "$work/restored"
PGOPTIONS="$options" pg_dump --format=custom --schema-only --dbname="$database" --file="$work/restored.dump"
if ! diff -u <(schema "$dump" expected) <(schema "$work/restored.dump" restored) > "$work/schema.diff"; then
  cat "$work/schema.diff" >&2
  echo "the restored schema differs from the backup's: drop the database and do not use this backup" >&2
  exit 1
fi
echo "restored $dump"
