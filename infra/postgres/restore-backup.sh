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

# A clean, provisioned install: the extension guard in place, nothing in
# the database but what provisioning makes, and nothing else of
# platform_migrator's on the server that the restore would hand over.
preconditions=$(superuser --tuples-only --no-align <<'SQL'
SELECT pg_catalog.concat_ws(',',
  CASE WHEN (SELECT count(*) FROM pg_catalog.pg_event_trigger AS trigger
             JOIN pg_catalog.pg_roles AS owner ON owner.oid OPERATOR(pg_catalog.=) trigger.evtowner
             JOIN pg_catalog.pg_proc AS function ON function.oid OPERATOR(pg_catalog.=) trigger.evtfoid
             JOIN pg_catalog.pg_roles AS function_owner ON function_owner.oid OPERATOR(pg_catalog.=) function.proowner
             WHERE trigger.evtname OPERATOR(pg_catalog.=) ANY (ARRAY['platform_refuse_extension_changes', 'platform_refuse_extension_drops']::pg_catalog.name[])
               AND trigger.evtenabled OPERATOR(pg_catalog.=) ANY (ARRAY['O', 'A']::"char"[])
               AND owner.rolsuper AND function_owner.rolsuper) OPERATOR(pg_catalog.<>) 2
       THEN 'the extension guard is missing or disabled' END,
  CASE WHEN EXISTS (
         SELECT 1 FROM pg_catalog.pg_namespace AS namespace
         WHERE namespace.nspname OPERATOR(pg_catalog.<>) ALL (ARRAY['pg_catalog', 'information_schema', 'pg_toast', 'public', 'platform_guard']::pg_catalog.name[])
           AND namespace.nspname OPERATOR(pg_catalog.!~) '^pg_(temp|toast_temp)_'
         UNION ALL
         SELECT 1 FROM pg_catalog.pg_class AS relation
         WHERE relation.relnamespace OPERATOR(pg_catalog.=) 'public'::pg_catalog.regnamespace
           AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend AS member
                           WHERE member.classid OPERATOR(pg_catalog.=) 'pg_catalog.pg_class'::pg_catalog.regclass
                             AND member.objid OPERATOR(pg_catalog.=) relation.oid
                             AND member.deptype OPERATOR(pg_catalog.=) 'e')
         UNION ALL
         SELECT 1 FROM pg_catalog.pg_proc AS function
         WHERE function.pronamespace OPERATOR(pg_catalog.=) 'public'::pg_catalog.regnamespace
           AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend AS member
                           WHERE member.classid OPERATOR(pg_catalog.=) 'pg_catalog.pg_proc'::pg_catalog.regclass
                             AND member.objid OPERATOR(pg_catalog.=) function.oid
                             AND member.deptype OPERATOR(pg_catalog.=) 'e')
         UNION ALL
         SELECT 1 FROM pg_catalog.pg_type AS type
         WHERE type.typnamespace OPERATOR(pg_catalog.=) 'public'::pg_catalog.regnamespace
           AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend AS member
                           WHERE member.classid OPERATOR(pg_catalog.=) 'pg_catalog.pg_type'::pg_catalog.regclass
                             AND member.objid OPERATOR(pg_catalog.=) type.oid
                             AND member.deptype OPERATOR(pg_catalog.=) 'e')
         UNION ALL SELECT 1 FROM pg_catalog.pg_largeobject_metadata
         UNION ALL SELECT 1 FROM pg_catalog.pg_publication
         UNION ALL SELECT 1 FROM pg_catalog.pg_policy
         UNION ALL SELECT 1 FROM pg_catalog.pg_extension
           WHERE extname OPERATOR(pg_catalog.<>) ALL (ARRAY['plpgsql', 'pgcrypto']::pg_catalog.name[]))
       THEN 'the database holds more than provisioning makes' END,
  CASE WHEN EXISTS (
         SELECT 1 FROM pg_catalog.pg_shdepend AS owned
         WHERE owned.refclassid OPERATOR(pg_catalog.=) 'pg_catalog.pg_authid'::pg_catalog.regclass
           AND owned.refobjid OPERATOR(pg_catalog.=) (SELECT oid FROM pg_catalog.pg_roles WHERE rolname OPERATOR(pg_catalog.=) :'owner')
           AND owned.deptype OPERATOR(pg_catalog.=) 'o'
           AND owned.dbid OPERATOR(pg_catalog.=) 0
           AND NOT (owned.classid OPERATOR(pg_catalog.=) 'pg_catalog.pg_database'::pg_catalog.regclass
                    AND owned.objid OPERATOR(pg_catalog.=) (SELECT oid FROM pg_catalog.pg_database WHERE datname OPERATOR(pg_catalog.=) :'database')))
       THEN 'platform_migrator owns another database or tablespace' END)
SQL
)
if [ -n "$preconditions" ]; then
  echo "restore onto a clean install, provisioned with infra/postgres/init/010_roles.sh: $preconditions" >&2
  exit 1
fi

work=$(mktemp -d)
released=0
started=0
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
# A restore that failed, or whose result is refused, may hold what the
# backup's code left: no one may use it. The database goes back to the
# bootstrap role and takes no connections; drop it.
quarantine() {
  PGOPTIONS="$options" psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 \
    --dbname="${RESTORE_MAINTENANCE_DATABASE:-postgres}" \
    --set=database="$database" --set=bootstrap="$bootstrap" <<'SQL' >/dev/null
ALTER DATABASE :"database" OWNER TO :"bootstrap";
ALTER DATABASE :"database" ALLOW_CONNECTIONS false;
SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity
  WHERE datname OPERATOR(pg_catalog.=) :'database' AND pid OPERATOR(pg_catalog.<>) pg_catalog.pg_backend_pid();
SQL
  echo "$database takes no connections now: drop it, provision a new one and do not use this backup until you know why it failed" >&2
}
cleanup() {
  status=$?
  trap - EXIT
  if [ "$released" = 0 ]; then release || status=1; fi
  if [ "$status" != 0 ] && [ "$started" = 1 ]; then quarantine || status=1; fi
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

# The table of contents, keeping what platform_migrator owns and casts
# (which have no owner; making one needs to own its types). Extensions
# come from provisioning. Writes the default privileges, applied on their
# own and first, to DIR/defaults; VERBOSE says what was left out.
contents() {
  awk -v owner="$owner" -v defaults="$1/defaults" -v verbose="$2" '
    /^;/ || NF == 0 { next }
    $4 == "DEFAULT" && $5 == "ACL" { if ($NF == owner) print > defaults; else skipped++; next }
    $4 == "CAST" && $5 == "-" { print; next }
    $4 == "EVENT" { skipped++; next }
    $NF == owner { print; next }
    { skipped++ }
    END { if (skipped && verbose) printf "%d entries not owned by %s were left out\n", skipped, owner > "/dev/stderr" }
  '
}
pg_restore --list "$dump" > "$work/contents"
contents "$work" verbose < "$work/contents" > "$work/restore.list"
touch "$work/defaults"
if awk '$4 == "BLOB" || $4 == "BLOBS" { found = 1 } END { exit !found }' "$work/contents"; then
  echo "the backup holds large objects, which the platform never makes: do not use it" >&2
  exit 1
fi
# Every extension the backup has must be installed already: only the
# bootstrap role installs extensions, through provisioning.
awk '$4 == "EXTENSION" && $5 == "-" { print $6 }' "$work/contents" | sort -u > "$work/extensions.wanted"
superuser --tuples-only --no-align --command='SELECT extname FROM pg_catalog.pg_extension' | sort -u > "$work/extensions.installed"
missing=$(comm -23 "$work/extensions.wanted" "$work/extensions.installed" | tr '\n' ' ')
if [ -n "$missing" ]; then
  echo "the backup needs extensions this install does not have: $missing; install them as the bootstrap role first" >&2
  exit 1
fi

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

# What only the bootstrap role changes: extensions and their members, large
# objects and event triggers. Backed-up code may change none of them.
fixed() {
  superuser --tuples-only --no-align <<'SQL'
SELECT 'extension ' OPERATOR(pg_catalog.||) extname::pg_catalog.text OPERATOR(pg_catalog.||) ' ' OPERATOR(pg_catalog.||) extversion
  FROM pg_catalog.pg_extension
UNION ALL
SELECT 'member ' OPERATOR(pg_catalog.||) pg_catalog.pg_describe_object(classid, objid, objsubid)
  FROM pg_catalog.pg_depend WHERE deptype OPERATOR(pg_catalog.=) 'e'
UNION ALL
SELECT 'large object ' OPERATOR(pg_catalog.||) oid::pg_catalog.text FROM pg_catalog.pg_largeobject_metadata
UNION ALL
SELECT 'event trigger ' OPERATOR(pg_catalog.||) evtname::pg_catalog.text OPERATOR(pg_catalog.||) ' ' OPERATOR(pg_catalog.||) evtenabled::pg_catalog.text
  FROM pg_catalog.pg_event_trigger
ORDER BY 1;
SQL
}
fixed > "$work/fixed.before"

until=$(date -u -d "+$hours hours" '+%Y-%m-%d %H:%M:%S+00')
started=1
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
ALTER ROLE :"loader" IN DATABASE :"database" RESET ALL;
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

fixed > "$work/fixed.after"
if ! diff -u "$work/fixed.before" "$work/fixed.after" > "$work/fixed.diff"; then
  cat "$work/fixed.diff" >&2
  echo "the backup changed extensions, large objects or event triggers while it was restored: do not use this backup" >&2
  exit 1
fi

# The restored schema must be the backup's: what the backup ran while it
# loaded may not have added a policy, a grant or an object.
schema() {
  pg_restore --list "$1" | contents "$work/$2" "" > "$work/$2.list"
  touch "$work/$2/defaults"
  cat "$work/$2/defaults" >> "$work/$2.list"
  pg_restore --schema-only --use-list="$work/$2.list" "${restrict[@]}" --file=- "$1"
}
# Newer releases frame their output with a random \restrict key: one fixed
# key makes both sides alike, and no line of the output is skipped.
restrict=()
if pg_restore --help | grep -q -- '--restrict-key'; then
  restrict=(--restrict-key="$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')")
fi
mkdir "$work/expected" "$work/restored"
PGOPTIONS="$options" pg_dump --format=custom --schema-only --dbname="$database" --file="$work/restored.dump"
if ! diff -u <(schema "$dump" expected) <(schema "$work/restored.dump" restored) > "$work/schema.diff"; then
  cat "$work/schema.diff" >&2
  echo "the restored schema differs from the backup's: drop the database and do not use this backup" >&2
  exit 1
fi
echo "restored $dump"
