#!/usr/bin/env bash
# Refuses extension statements, transaction control and psql meta-commands
# (infra/postgres/check-plugin-migration.awk) in every plugin migration of the
# checkout (or of the tree given as the first argument). The platform's own
# migrations under crates/platform-db/migrations may create extensions and
# are not read. The migration runner applies the same check, and refuses a
# plugin migration that changes the installed extensions however it is
# written (infra/postgres/run-migrations.sh).
set -Eeuo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
root="${1:-$repository_root}"
checker="$repository_root/infra/postgres/check-plugin-migration.awk"

mapfile -d '' migrations < <(find "$root/plugins" -path '*/migrations/*.sql' -type f -print0 | sort -z)
if (( ${#migrations[@]} == 0 )); then
  printf 'no plugin migrations found under %s/plugins\n' "$root" >&2
  exit 1
fi
LC_ALL=C awk -f "$checker" "${migrations[@]}"
printf 'plugin migrations hold no extension statements, transaction control or psql meta-commands (%d files)\n' "${#migrations[@]}"
