#!/usr/bin/env bash
# Tests the plugin migration check (#337) against its
# fixtures, with the system's awk and, when it is installed, BusyBox's,
# which the migration image runs.
set -Eeuo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repository_root"
checker=infra/postgres/check-plugin-migration.awk
fixtures=scripts/fixtures/plugin-migration-check
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

awks=("awk")
if command -v busybox >/dev/null 2>&1; then awks+=("busybox awk"); fi

for implementation in "${awks[@]}"; do
  # Every statement in the refused fixture is reported, with its line.
  status=0
  LC_ALL=C $implementation -f "$checker" "$fixtures/refused.sql" > "$scratch/refused" || status=$?
  [[ $status -eq 1 ]] || { echo "$implementation: refused.sql exited $status, not 1" >&2; exit 1; }
  diff -u "$fixtures/refused.expected" "$scratch/refused"

  # Comments, strings, quoted identifiers and longer words are not.
  LC_ALL=C $implementation -f "$checker" "$fixtures/allowed.sql" > "$scratch/allowed"
  [[ ! -s "$scratch/allowed" ]] || { cat "$scratch/allowed" >&2; exit 1; }
  echo "$implementation: fixtures pass"
done

# The checkout's plugin migrations pass, and the platform's first
# migration, which creates pgcrypto, is not read.
bash scripts/check-plugin-migrations.sh
grep -qi 'CREATE EXTENSION' crates/platform-db/migrations/0001_core.sql

# A plugin migration with one fails the repository check, naming it.
mkdir -p "$scratch/tree/plugins/probe/migrations"
cp "$fixtures/allowed.sql" "$scratch/tree/plugins/probe/migrations/0001_allowed.sql"
printf 'SELECT 1;\n\ncreate\n  extension pgcrypto;\n' > "$scratch/tree/plugins/probe/migrations/0002_refused.sql"
status=0
output=$(bash scripts/check-plugin-migrations.sh "$scratch/tree" 2>&1) || status=$?
[[ $status -ne 0 ]]
grep -qx "$scratch/tree/plugins/probe/migrations/0002_refused.sql:3: CREATE EXTENSION is not allowed in a plugin migration" <<<"$output"
echo "the plugin migration check passes its tests"
