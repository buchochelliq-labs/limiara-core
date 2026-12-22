#!/usr/bin/env bash
# Tests scripts/check-migration-numbers.sh against small repositories.
set -Eeuo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
checker="$repository_root/scripts/check-migration-numbers.sh"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

server=crates/platform-db/migrations
files=crates/platform-objects/migrations/sqlite

git_quiet() {
  git -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false "$@" >/dev/null 2>&1
}

# A repository whose main has server migrations 0001 and 0002 and no
# workspace-file migration, with a branch `change` checked out.
new_repository() {
  local directory="$scratch/$1"
  mkdir -p "$directory/$server" "$directory/$files"
  cd "$directory"
  git_quiet init --initial-branch=main
  echo 'SELECT 1;' > "$server/0001_core.sql"
  echo 'SELECT 2;' > "$server/0002_more.sql"
  echo 'rules' > "$files/README.md"
  git_quiet add .
  git_quiet commit -m base
  git_quiet checkout -b change
}

commit() {
  git_quiet add -A
  git_quiet commit -m "$1"
}

# main gains a file after the branch left it.
main_gains() {
  git_quiet checkout main
  mkdir -p "$(dirname "$1")"
  echo 'SELECT 3;' > "$1"
  commit "main: $1"
  git_quiet checkout change
}

passes() {
  bash "$checker" main >/dev/null 2>"$scratch/stderr" \
    || { echo "$1: expected a pass" >&2; cat "$scratch/stderr" >&2; exit 1; }
  echo "ok: $1"
}

refused() {
  local status=0
  bash "$checker" main >/dev/null 2>"$scratch/stderr" || status=$?
  [[ $status -eq 1 ]] || { echo "$1: exited $status, not 1" >&2; cat "$scratch/stderr" >&2; exit 1; }
  grep -qF -- "$2" "$scratch/stderr" \
    || { echo "$1: the message does not say '$2'" >&2; cat "$scratch/stderr" >&2; exit 1; }
  echo "ok: $1"
}

new_repository nothing
echo change > note.txt
commit "no migration"
passes "a branch with no migration"

new_repository next
echo 'SELECT 3;' > "$server/0003_new.sql"
echo '-- New.' > "$files/0075_new.sql"
echo '-- Next.' > "$files/0076_next.sql"
commit "next numbers"
passes "the next numbers in both directories"

new_repository taken
echo 'SELECT 3;' > "$server/0003_mine.sql"
commit "0003"
main_gains "$server/0003_theirs.sql"
refused "a server number main took meanwhile" "$server/0003_mine.sql must be numbered above 0003"

new_repository lower
echo '-- Mine.' > "$files/0075_mine.sql"
commit "0075"
main_gains "$files/0076_theirs.sql"
refused "a workspace-file number below one main shipped" "$files/0075_mine.sql must be numbered above 0076"
# Renumbered above it, and merged with main, it passes.
git mv "$files/0075_mine.sql" "$files/0077_mine.sql"
commit "renumber"
git_quiet merge --no-edit main
passes "renumbered above main's newest, after merging main"

new_repository frozen
echo '-- Low.' > "$files/0074_low.sql"
commit "0074"
refused "a workspace-file number at the frozen steps" "$files/0074_low.sql must be numbered above 0074"

new_repository edited
echo 'SELECT 22;' > "$server/0002_more.sql"
commit "edit"
refused "an edit to a migration on main" "$server/0002_more.sql is already on main"

new_repository renamed
git mv "$server/0002_more.sql" "$server/0004_more.sql"
commit "rename"
refused "a rename of a migration on main" "$server/0002_more.sql is already on main"

new_repository removed
git rm -q "$server/0001_core.sql"
commit "remove"
refused "a removed migration" "$server/0001_core.sql is already on main"

new_repository misnamed
echo 'SELECT 3;' > "$server/3_new.sql"
commit "bad name"
refused "a name that is not NNNN_name.sql" "$server/3_new.sql is not named NNNN_name.sql"

new_repository behind
main_gains "$server/0003_theirs.sql"
echo change > note.txt
commit "no migration, behind main"
passes "a branch behind main that adds no migration"

cd "$repository_root"
status=0
bash "$checker" no-such-ref >/dev/null 2>&1 || status=$?
[[ $status -eq 2 ]] || { echo "an unknown base exited $status, not 2" >&2; exit 1; }
echo "ok: an unknown base is a usage error"
