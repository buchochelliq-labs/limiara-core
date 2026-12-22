#!/usr/bin/env bash
# Checks the migrations a branch adds against the branch it merges into.
#
#   bash scripts/check-migration-numbers.sh <base ref>
#
# In each migration directory, a file the branch adds must be numbered
# above the newest migration on the base. A lower number would be applied
# after the higher one by every database that already ran the higher one,
# and before it by a new database. The branch must also leave the base's
# migrations as they are: an applied migration's checksum is recorded, so
# a changed, renamed or removed file stops the databases that ran it.
#
# The workspace-file directory also has a floor: the steps up to it live in
# crates/platform-objects/src/store/sqlite.rs and are frozen.
set -Eeuo pipefail

base="${1:?usage: check-migration-numbers.sh <base ref>}"
git rev-parse --verify --quiet "$base^{commit}" >/dev/null \
  || { echo "check-migration-numbers: $base is not a commit here" >&2; exit 2; }
merge_base="$(git merge-base "$base" HEAD)" \
  || { echo "check-migration-numbers: $base and HEAD share no history" >&2; exit 2; }

failed=0
problem() {
  echo "check-migration-numbers: $*" >&2
  failed=1
}

# check <directory> <floor>: <floor> is the lowest "newest" the base can have.
check() {
  local directory="$1" newest="$2" file name number status

  # The newest migration on the base, as it is now.
  while IFS= read -r file; do
    name="${file##*/}"
    [[ "$name" =~ ^([0-9]{4})_[a-z0-9_]+\.sql$ ]] || continue
    number=$((10#${BASH_REMATCH[1]}))
    (( number > newest )) && newest=$number
  done < <(git ls-tree --name-only "$base" -- "$directory/")

  # What the branch did in the directory since it left the base.
  while IFS=$'\t' read -r status file; do
    [[ -n "$file" ]] || continue
    name="${file##*/}"
    [[ "$file" == "$directory/$name" && "$name" == *.sql ]] || continue
    if [[ "$status" != A ]]; then
      problem "$file is already on $base and must not be changed, renamed or removed; add a new migration instead"
      continue
    fi
    if [[ ! "$name" =~ ^([0-9]{4})_[a-z0-9_]+\.sql$ ]]; then
      problem "$file is not named NNNN_name.sql"
      continue
    fi
    number=$((10#${BASH_REMATCH[1]}))
    if (( number <= newest )); then
      problem "$file must be numbered above $(printf '%04d' "$newest"), the newest migration on $base; rename it to the next free number"
    fi
  done < <(git diff --no-renames --name-status "$merge_base" HEAD -- "$directory/")
}

check crates/platform-db/migrations 0
check crates/platform-objects/migrations/sqlite 74

if (( failed )); then exit 1; fi
echo "check-migration-numbers: new migrations are numbered above those on $base"
