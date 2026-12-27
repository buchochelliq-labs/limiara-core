#!/usr/bin/env bash
# The place lists an app build carries (ADR 0046 §4.5). Their files are not
# in this repository: they are in a private store the owner keeps.
#
#   place-lists.sh fetch FOLDER    fetches the files place-lists.json names
#                                  into FOLDER, when the store is configured
#   place-lists.sh check IPA       fails unless a built app has them
#
# The store is a repository on GitHub, read with a token that can do nothing
# else. PLACE_LISTS_REPOSITORY (owner/name) and PLACE_LISTS_TOKEN come from
# the `testflight` environment's secrets. Neither is ever printed. A list is
# at RELEASE/FILE there. The app's own build checks each file's SHA-256.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
table=${PLACE_LISTS_TABLE:-$root/apps/device-shell/src-tauri/place-lists.json}
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
rows=

fail() {
  echo "::error::$*" >&2
  exit 1
}

# A row of the lists' columns for each list, into `rows`. A table that cannot
# be read, or that names none, is a mistake and not an app without lists.
listed() {
  rows=$(jq -er ".lists[] | [$1] | @tsv" "$table" 2>/dev/null) && [[ -n "$rows" ]] ||
    fail "place-lists.json could not be read, or names no list"
}

fetch() {
  local folder=$1 repository=${PLACE_LISTS_REPOSITORY:-} token=${PLACE_LISTS_TOKEN:-}
  if [[ -z "$repository" && -z "$token" ]]; then
    echo "::warning::This build has no place lists: PLACE_LISTS_REPOSITORY and PLACE_LISTS_TOKEN are not set. The app does not offer finding an address step by step. See docs/operations/testflight.md, Place lists."
    {
      echo "### No place lists in this build"
      echo
      echo "The store they come from is not configured, so the app does not offer finding an address step by step. See docs/operations/testflight.md, Place lists."
    } >>"$summary"
    return
  fi
  [[ -n "$repository" && -n "$token" ]] ||
    fail "Place lists need both PLACE_LISTS_REPOSITORY and PLACE_LISTS_TOKEN, and one of them is not set"
  # Neither value is said to be wrong by showing it.
  [[ "$repository" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || fail "PLACE_LISTS_REPOSITORY is not owner/name"
  [[ "$token" =~ ^[A-Za-z0-9_]+$ ]] || fail "PLACE_LISTS_TOKEN is not a token"
  listed '.release, .file, (.size | tostring)'
  mkdir -p "$folder"
  local release file size got
  while IFS=$'\t' read -r release file size; do
    # The address and the token go in through a pipe: the list of running
    # programs shows a command's arguments. What curl says is dropped, since
    # it may name the address.
    curl --config - --output "$folder/$file" 2>/dev/null <<<"silent
fail
retry = 3
max-time = 300
max-filesize = 67108864
url = \"${PLACE_LISTS_API:-https://api.github.com}/repos/$repository/contents/$release/$file\"
header = \"Authorization: Bearer $token\"
header = \"Accept: application/vnd.github.raw+json\"
header = \"X-GitHub-Api-Version: 2022-11-28\"" ||
      fail "$release/$file could not be fetched from the place lists' store (curl exit status $?). Check that the token has not expired, that it can read the repository's contents, and that the file is there."
    got=$(wc -c <"$folder/$file" | tr -d ' ')
    [[ "$got" == "$size" ]] || fail "$release/$file has $got bytes and place-lists.json says $size"
    echo "Fetched $release/$file, $size bytes"
  done <<<"$rows"
  [[ -z "${GITHUB_ENV:-}" ]] || echo "TAURI_PLACE_LISTS=$folder" >>"$GITHUB_ENV"
}

# Whether the lists are in the app: a build that was not told of them has
# none and does not fail.
check() {
  local ipa=$1 app country release sha256
  listed '.country, .release, .sha256'
  app=$(mktemp)
  # shellcheck disable=SC2064
  trap "rm -f '$app'" EXIT
  unzip -p "$ipa" 'Payload/*.app/*' >"$app" || fail "$ipa could not be read"
  echo "### Place lists in this build" >>"$summary"
  echo >>"$summary"
  while IFS=$'\t' read -r country release sha256; do
    LC_ALL=C grep -qaF "$sha256" "$app" ||
      fail "the place list for $country was fetched and is not in the app"
    echo "- $country, release $release" | tee -a "$summary"
  done <<<"$rows"
}

case "${1:-}" in
fetch) fetch "${2:?a folder}" ;;
check) check "${2:?an .ipa}" ;;
*) fail "usage: place-lists.sh fetch FOLDER | check IPA" ;;
esac
