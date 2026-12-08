#!/usr/bin/env bash
# Restores a custom-format dump of the platform database onto a clean,
# provisioned install (docs/operations/backup-restore.md, #338).
#
# Usage: restore-backup.sh DUMP
#
# Connects with the libpq variables (PGHOST, PGPORT, PGDATABASE, PGUSER,
# PGPASSWORD) as the bootstrap superuser. PGDATABASE defaults to platform.
#
# A backup is code as well as rows: its functions, checks, triggers and
# policies run once it is restored. So before anything of it is loaded,
# its schema must be exactly what this install's migrations make, as far
# as the backup's migration ledger says it went: the restore migrates a
# reference database, a copy of the clean install, as platform_migrator,
# with the migrations under PLATFORM_MIGRATIONS_ROOT for the plugins in
# PLATFORM_ENABLED_PLUGINS (the same settings as run-migrations.sh), and
# compares the two. A backup with any object, grant, policy or function
# body that the migrations do not make is refused, and the target is left
# as it was. PLATFORM_MIGRATOR_PASSWORD is platform_migrator's password,
# for that migration.
#
# What loads, then, is the migrations' own code, and it still never runs
# as a superuser or as platform_migrator while it loads. The superuser
# restores nothing itself. It makes a temporary role, platform_restore,
# that logs in as itself and restores everything with --no-owner: it is not
# a superuser and is no member of platform_migrator, so it owns what it
# restores and code that runs gets its rights only. It bypasses row-level
# security so it can load every workspace's rows.
#
# platform_restore logs in only while a section restores, with a new
# password each time; the restore fails if anything changed that password
# or still holds a session once a section ends. It is a member of
# platform_migrator, without SET, only to apply the backup's default
# privileges, the first step. While the restore runs, the database belongs
# to the bootstrap role and no other role may connect to it, so backed-up
# code cannot change the database's settings for the superuser sessions
# that follow, and no service sees a database that is not yet checked.
# The role expires after RESTORE_HOURS (12) hours, in case its cleanup
# cannot run, and preflight refuses a server where it is left. Its
# password never reaches the server's log or a command line.
#
# Once loaded, platform_restore hands everything to platform_migrator and
# is dropped, and the restore checks again: no settings, extensions, large
# objects or event triggers changed, the ledger is the reference's and the
# schema is the reference's. Only then does the database go back to
# platform_migrator with its connection grants. A restore that fails or
# is refused once it has started leaves the database taking no
# connections: drop it, provision a new one and do not use the backup
# until you know why.
#
# Only what platform_migrator owns is restored, with casts. The extension
# guard, roles, extensions and anything else a superuser owns come from
# provisioning, never from the backup. `api restore-check` compares the
# dump with the backup's manifest first.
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
reference="${database}_restore_reference"
migrations_root="${PLATFORM_MIGRATIONS_ROOT:-/workspace}"
enabled_plugins="${PLATFORM_ENABLED_PLUGINS-contacts}"
script_directory=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
: "${PLATFORM_MIGRATOR_PASSWORD:?PLATFORM_MIGRATOR_PASSWORD is required: the reference database is migrated as platform_migrator}"
case "$hours" in '' | *[!0-9]*) echo "RESTORE_HOURS must be a whole number" >&2; exit 2 ;; esac

# The bootstrap role's sessions: settings a database or role could carry
# are overridden by the client's, and nothing is logged.
options="-c role=none -c search_path=pg_catalog -c default_transaction_read_only=off -c statement_timeout=0 -c lock_timeout=0 -c log_statement=none -c log_min_duration_statement=-1"
superuser() {
  PGOPTIONS="$options" psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 --dbname="$database" \
    --set=loader="$loader" --set=owner="$owner" --set=database="$database" "$@"
}
# The same, connected to the maintenance database: to make, close or drop
# a database, nothing may be connected to it.
maintenance() {
  PGOPTIONS="$options" psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 \
    --dbname="${RESTORE_MAINTENANCE_DATABASE:-postgres}" \
    --set=database="$database" --set=reference="$reference" --set=owner="$owner" "$@"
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
if [ "$(superuser --tuples-only --no-align --command="SELECT count(*) FROM pg_catalog.pg_database WHERE datname OPERATOR(pg_catalog.=) '$reference'")" != 0 ]; then
  echo "$reference already exists: an earlier restore did not finish; drop it" >&2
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
       THEN 'platform_migrator owns another database or tablespace' END,
  CASE WHEN EXISTS (
         SELECT 1 FROM pg_catalog.pg_stat_activity
         WHERE datname OPERATOR(pg_catalog.=) :'database' AND pid OPERATOR(pg_catalog.<>) pg_catalog.pg_backend_pid())
       THEN 'something else is connected to the database; stop the services first' END)
SQL
)
if [ -n "$preconditions" ]; then
  echo "restore onto a clean install, provisioned with infra/postgres/init/010_roles.sh: $preconditions" >&2
  exit 1
fi

work=$(mktemp -d)
released=0
started=0
reference_made=0
# Hands what platform_restore owns to platform_migrator and drops it. The
# database stays the bootstrap role's, closed to the services, until the
# result is checked.
release() {
  superuser <<'SQL' >/dev/null
SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname OPERATOR(pg_catalog.=) :'loader') AS loader_exists \gset
\if :loader_exists
ALTER ROLE :"loader" NOLOGIN PASSWORD NULL;
SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity
  WHERE usename OPERATOR(pg_catalog.=) :'loader';
SELECT pg_catalog.format('ROLLBACK PREPARED %L', gid) FROM pg_catalog.pg_prepared_xacts
  WHERE owner OPERATOR(pg_catalog.=) :'loader' AND database OPERATOR(pg_catalog.=) :'database'
\gexec
REASSIGN OWNED BY :"loader" TO :"owner";
DROP OWNED BY :"loader";
DROP ROLE :"loader";
\endif
SQL
  released=1
}
# A restore that failed, or whose result is refused, may hold what the
# backup's code left: no one may use it. The database goes back to the
# bootstrap role and takes no connections; drop it.
quarantine() {
  if maintenance --set=bootstrap="$bootstrap" <<'SQL' >/dev/null; then
ALTER DATABASE :"database" OWNER TO :"bootstrap";
ALTER DATABASE :"database" ALLOW_CONNECTIONS false;
SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity
  WHERE datname OPERATOR(pg_catalog.=) :'database' AND pid OPERATOR(pg_catalog.<>) pg_catalog.pg_backend_pid();
SQL
    echo "$database takes no connections now: drop it, provision a new one and do not use this backup until you know why it failed" >&2
  else
    echo "could not close $database: do not start the services; as the bootstrap role, run ALTER DATABASE $database ALLOW_CONNECTIONS false, then drop it" >&2
    return 1
  fi
}
cleanup() {
  status=$?
  trap - EXIT
  if [ "$started" = 1 ] && [ "$released" = 0 ]; then release || status=1; fi
  if [ "$status" != 0 ] && [ "$started" = 1 ]; then quarantine || status=1; fi
  if [ "$reference_made" = 1 ]; then
    maintenance --command="DROP DATABASE IF EXISTS \"$reference\" WITH (FORCE)" >/dev/null ||
      { echo "could not drop $reference: drop it as the bootstrap role" >&2; status=1; }
  fi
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

# The script DUMP's restorable entries make, as NAME.sql, with every
# statement pg_restore would run: the objects, the COPY statements, the
# sequence positions and the post-data entries. What is not compared is
# only what is not code: the rows each COPY loads (pg_restore sends them as
# data, never as statements), the values a sequence is set to, and the
# server and pg_dump versions in the header. A setval of any other shape is
# compared as written. Newer releases frame the script with a random
# \restrict key: one fixed key makes every script alike. With
# --schema-only, the objects alone.
#
# A table's rows are the dump's own bytes and end at the first line that
# is \. (the server ignores whatever a copy sends after it). So each
# table's data is printed on its own, its rows are left out up to that
# line, and everything after it is compared: text the dump adds there,
# made to look like the next entries, cannot hide them.
restrict=()
if pg_restore --help | grep -q -- '--restrict-key'; then
  restrict=(--restrict-key="$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')")
fi
normalise() {
  awk -v rows="$1" '
    copying { if ($0 == "\\.") { copying = 0; print } ; next }
    header && /^-- Dumped (from database|by pg_dump) version / { next }
    /^SET / { header = 0 }
    rows && !started && /^COPY .* FROM stdin;$/ { print; copying = 1; started = 1; next }
    /^SELECT pg_catalog\.setval\(\x27[A-Za-z0-9_."]+\x27, -?[0-9]+, (true|false)\);$/ {
      sub(/, -?[0-9]+, (true|false)\);$/, ", ?, ?);")
    }
    { print }
    END { if (copying) print "-- the rows never end" }
  ' header=1
}
script() {
  local dump=$1 name=$2 line
  shift 2
  mkdir -p "$work/$name"
  pg_restore --list "$dump" | contents "$work/$name" "" > "$work/$name.list"
  touch "$work/$name/defaults"
  cat "$work/$name/defaults" >> "$work/$name.list"
  awk '!($4 == "TABLE" && $5 == "DATA")' "$work/$name.list" > "$work/$name.entries"
  pg_restore --no-owner --use-list="$work/$name.entries" "${restrict[@]}" "$@" --file=- "$dump" |
    normalise 0 > "$work/$name.sql"
  if [ "$*" != --schema-only ]; then
    awk '$4 == "TABLE" && $5 == "DATA"' "$work/$name.list" > "$work/$name.data"
    while IFS= read -r line; do
      printf '%s\n' "$line" > "$work/$name/entry"
      printf -- '-- data entry\n' >> "$work/$name.sql"
      pg_restore --no-owner --use-list="$work/$name/entry" "${restrict[@]}" --file=- "$dump" |
        normalise 1 >> "$work/$name.sql"
    done < "$work/$name.data"
  fi
}
# Ledger rows, read from COPY text on standard input, as "PLUGIN
# MIGRATION CHECKSUM" lines: only the platform's own rows, in the names
# run-migrations.sh accepts. Fails on any other row, or on none.
ledger_rows() {
  awk '
    {
      if (split($0, field, "\t") != 4) { bad = 1; next }
      if (field[1] != "00000000-0000-0000-0000-000000000000" || field[2] !~ /^[a-z0-9.-]+$/ ||
          field[3] !~ /^[A-Za-z0-9._-]+$/ || field[4] !~ /^[0-9a-f]+$/ || length(field[4]) != 64) { bad = 1; next }
      print field[2] " " field[3] " " field[4]
      rows++
    }
    END { exit !(!bad && rows > 0) }
  ' | LC_ALL=C sort
}
# A database's ledger, read with COPY: it reads a plain table's values and
# refuses anything else (a view a migration put in its place), so no
# function runs as the superuser that reads it.
ledger_of() {
  PGOPTIONS="$options" psql --quiet --no-psqlrc --set=ON_ERROR_STOP=1 --dbname="$1" \
    --command="COPY public.plugin_migration_ledger (tenant_id, plugin_id, migration_id, checksum) TO STDOUT" |
    ledger_rows
}
# The backup's ledger rows, and the migrations to run for them.
pg_restore --data-only --schema=public --table=plugin_migration_ledger --file="$work/ledger.data" "$dump"
if ! awk '
    copying && $0 == "\\." { copying = 0; next }
    copying {
      n = split($0, field, "\t")
      if (n != columns) { bad = 1; next }
      print field[at["tenant_id"]] "\t" field[at["plugin_id"]] "\t" field[at["migration_id"]] "\t" field[at["checksum"]]
      next
    }
    /^COPY public\.plugin_migration_ledger \(/ {
      found++
      list = $0; sub(/^[^(]*\(/, "", list); sub(/\).*$/, "", list)
      columns = split(list, name, ", ")
      for (i = 1; i <= columns; i++) at[name[i]] = i
      if (!("tenant_id" in at) || !("plugin_id" in at) || !("migration_id" in at) || !("checksum" in at)) bad = 1
      copying = 1
    }
    END { exit !(found == 1 && !bad) }
  ' "$work/ledger.data" | ledger_rows > "$work/ledger.wanted"; then
  echo "the backup has no migration ledger this platform could write: do not use it" >&2
  exit 1
fi
awk '{ print $1 "/" $2 }' "$work/ledger.wanted" > "$work/only"

# The reference: a copy of this clean install, migrated as far as the
# backup was, by platform_migrator and the same runner as an upgrade.
maintenance <<'SQL' >/dev/null
CREATE DATABASE :"reference" TEMPLATE :"database" OWNER :"owner";
REVOKE ALL ON DATABASE :"reference" FROM PUBLIC;
SQL
reference_made=1
if ! PGDATABASE="$reference" PGUSER="$owner" PGPASSWORD="$PLATFORM_MIGRATOR_PASSWORD" PGHOST="${PGHOST-}" \
  PGOPTIONS="-c statement_timeout=0 -c lock_timeout=0 -c default_transaction_read_only=off" \
  PLATFORM_MIGRATIONS_ROOT="$migrations_root" PLATFORM_ENABLED_PLUGINS="$enabled_plugins" \
  PLATFORM_MIGRATIONS_ONLY="$work/only" \
  sh "$script_directory/run-migrations.sh" > "$work/reference.log" 2>&1; then
  cat "$work/reference.log" >&2
  echo "could not migrate a reference database for the backup: check PLATFORM_MIGRATIONS_ROOT and PLATFORM_ENABLED_PLUGINS" >&2
  exit 1
fi
if ! ledger_of "$reference" > "$work/ledger.reference"; then
  echo "could not read the reference database's migration ledger" >&2
  exit 1
fi
if ! diff -u "$work/ledger.wanted" "$work/ledger.reference" > "$work/ledger.diff"; then
  cat "$work/ledger.diff" >&2
  echo "the backup ran migrations this install does not have, or other versions of them: install the version and plugins the backup was made with (PLATFORM_MIGRATIONS_ROOT, PLATFORM_ENABLED_PLUGINS)" >&2
  exit 1
fi
PGOPTIONS="$options" pg_dump --format=custom --dbname="$reference" --file="$work/reference.dump"
script "$work/reference.dump" reference
script "$work/reference.dump" reference-schema --schema-only
script "$dump" backup
if ! diff -u "$work/reference.sql" "$work/backup.sql" > "$work/schema.diff"; then
  cat "$work/schema.diff" >&2
  echo "the backup's schema differs from what this install's migrations make: do not use this backup" >&2
  exit 1
fi

# The database's grants, given back once the restore is checked. Until
# then only platform_restore may connect.
superuser --tuples-only --no-align <<'SQL' > "$work/grants.sql"
SELECT pg_catalog.format('GRANT %s ON DATABASE %I TO %s%s;', acl.privilege_type, :'database',
         CASE WHEN acl.grantee OPERATOR(pg_catalog.=) 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(acl.grantee)) END,
         CASE WHEN acl.is_grantable THEN ' WITH GRANT OPTION' ELSE '' END)
FROM pg_catalog.pg_database AS d,
     pg_catalog.aclexplode(COALESCE(d.datacl, pg_catalog.acldefault('d', d.datdba))) AS acl
WHERE d.datname OPERATOR(pg_catalog.=) :'database' AND acl.grantee OPERATOR(pg_catalog.<>) d.datdba;
SQL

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
SELECT pg_catalog.format('REVOKE ALL ON DATABASE %I FROM %s', :'database',
         CASE WHEN acl.grantee OPERATOR(pg_catalog.=) 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(acl.grantee)) END)
FROM pg_catalog.pg_database AS d,
     pg_catalog.aclexplode(COALESCE(d.datacl, pg_catalog.acldefault('d', d.datdba))) AS acl
WHERE d.datname OPERATOR(pg_catalog.=) :'database' AND acl.grantee OPERATOR(pg_catalog.<>) d.datdba
GROUP BY acl.grantee
\gexec
GRANT CREATE, CONNECT, TEMPORARY ON DATABASE :"database" TO :"loader";
REASSIGN OWNED BY :"owner" TO :"loader";
SQL

# Lets platform_restore log in, with a new password, for one pg_restore,
# and records a digest of what the server keeps of it.
password=
verifier=
open_loader() {
  password=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
  verifier=$(RESTORE_PASSWORD="$password" superuser --tuples-only --no-align "$@" <<'SQL'
SET pg_stat_statements.track_utility = off;
\getenv password RESTORE_PASSWORD
ALTER ROLE :"loader" RESET ALL;
ALTER ROLE :"loader" IN DATABASE :"database" RESET ALL;
ALTER ROLE :"loader" LOGIN PASSWORD :'password';
SELECT pg_catalog.md5(rolpassword) FROM pg_catalog.pg_authid WHERE rolname OPERATOR(pg_catalog.=) :'loader';
SQL
)
}
# Ends the role's sessions and logins. Code that ran as it could have set
# its password, to log in as it once pg_restore let go of its one
# connection: the restore fails if the password is not the one it set.
close_loader() {
  local now
  now=$(superuser --tuples-only --no-align <<'SQL'
ALTER ROLE :"loader" NOLOGIN;
SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity
  WHERE usename OPERATOR(pg_catalog.=) 'platform_restore';
DO $wait$
BEGIN
  FOR attempt IN 1..100 LOOP
    EXIT WHEN NOT EXISTS (SELECT 1 FROM pg_catalog.pg_stat_activity
                          WHERE usename OPERATOR(pg_catalog.=) 'platform_restore');
    PERFORM pg_catalog.pg_sleep(0.1);
  END LOOP;
  IF EXISTS (SELECT 1 FROM pg_catalog.pg_stat_activity WHERE usename OPERATOR(pg_catalog.=) 'platform_restore') THEN
    RAISE EXCEPTION 'platform_restore still has a session';
  END IF;
END
$wait$;
SELECT pg_catalog.md5(rolpassword) OPERATOR(pg_catalog.||) ' ' OPERATOR(pg_catalog.||)
       (SELECT count(*) FROM pg_catalog.pg_prepared_xacts WHERE owner OPERATOR(pg_catalog.=) :'loader')::pg_catalog.text
  FROM pg_catalog.pg_authid WHERE rolname OPERATOR(pg_catalog.=) :'loader';
ALTER ROLE :"loader" PASSWORD NULL;
SQL
)
  if [ "${now% *}" != "$verifier" ]; then
    echo "the backup changed the temporary role's password while it restored: do not use this backup" >&2
    exit 1
  fi
  if [ "${now##* }" != 0 ]; then
    echo "the backup left a prepared transaction while it restored: do not use this backup" >&2
    exit 1
  fi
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
# identity: a membership without SET, for this step alone. It restores no
# object, so nothing of the backup's runs in it.
if [ -s "$work/defaults" ]; then
  superuser --command="GRANT \"$owner\" TO \"$loader\" WITH INHERIT TRUE, SET FALSE" >/dev/null
  as_loader "$work/defaults"
  superuser --command="REVOKE \"$owner\" FROM \"$loader\"" >/dev/null
fi
as_loader "$work/restore.list" --section=pre-data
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

# What loaded must still be the reference: nothing the code that ran
# while it loaded added (a policy, a grant, an object), checked before
# anything reads the restored tables, and the same ledger.
PGOPTIONS="$options" pg_dump --format=custom --schema-only --dbname="$database" --file="$work/restored.dump"
script "$work/restored.dump" restored --schema-only
if ! diff -u "$work/reference-schema.sql" "$work/restored.sql" > "$work/schema.diff"; then
  cat "$work/schema.diff" >&2
  echo "the restored schema differs from what this install's migrations make: drop the database and do not use this backup" >&2
  exit 1
fi
if ! ledger_of "$database" > "$work/ledger.restored" ||
  ! diff -u "$work/ledger.reference" "$work/ledger.restored" > "$work/ledger.diff"; then
  cat "$work/ledger.diff" >&2 2>/dev/null || true
  echo "the restored migration ledger differs from the backup's: do not use this backup" >&2
  exit 1
fi

# Checked: the database goes back to platform_migrator, with its grants.
superuser <<'SQL' >/dev/null
ALTER DATABASE :"database" OWNER TO :"owner";
SQL
superuser --file="$work/grants.sql" >/dev/null
echo "restored $dump"
