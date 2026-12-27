#!/usr/bin/env bash
# Tests scripts/place-lists.sh against a store on this machine.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
work=$(mktemp -d)
server=
trap '[[ -z "$server" ]] || kill "$server" 2>/dev/null || true; rm -rf "$work"' EXIT
token=ghs_123_made-up.value
repository=someone/hidden-store

mkdir -p "$work/store/repos/$repository/contents/2026-10"
printf 'made-up list' >"$work/store/repos/$repository/contents/2026-10/xx.places"
cat >"$work/server.py" <<'PY'
import functools, http.server, sys
class Store(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.headers.get('Authorization') != 'Bearer ' + sys.argv[2]:
            return self.send_error(401)
        super().do_GET()
    def log_message(self, *_): pass
server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Store, directory=sys.argv[1]))
print(server.server_port, flush=True)
server.serve_forever()
PY
python3 "$work/server.py" "$work/store" "$token" >"$work/port" &
server=$!
for _ in $(seq 50); do [[ -s "$work/port" ]] && break; sleep 0.1; done

sha256=$(printf '%064d' 7)
table() { jq -n --argjson size "$1" --arg sha256 "$sha256" '{lists: [{country: "XX", file: "xx.places", release: "2026-10", size: $size, sha256: $sha256}]}' >"$work/table.json"; }
table 12

# run STATUS NAME=VALUE... -- ARGUMENTS: what it prints is in $work/said, and
# never holds the token or the store's name.
run() {
  local expected=$1 status=0 variables=()
  shift
  while [[ "$1" != -- ]]; do variables+=("$1"); shift; done
  shift
  : >"$work/env"
  : >"$work/summary"
  : >"$work/output"
  env -u PLACE_LISTS_REPOSITORY -u PLACE_LISTS_TOKEN -u PLACE_LISTS_HAS_APP_ID -u PLACE_LISTS_HAS_APP_KEY GITHUB_OUTPUT="$work/output" PLACE_LISTS_TABLE="$work/table.json" \
    PLACE_LISTS_API="http://127.0.0.1:$(cat "$work/port")" GITHUB_ENV="$work/env" GITHUB_STEP_SUMMARY="$work/summary" \
    "${variables[@]}" bash "$root/scripts/place-lists.sh" "$@" >"$work/said" 2>&1 || status=$?
  [[ "$status" == "$expected" ]] || { echo "expected $expected, got $status:"; cat "$work/said"; exit 1; }
  # The runner reads this line, and shows it without the name.
  ! { grep -vxF '::add-mask::hidden-store' "$work/said"; cat "$work/env" "$work/summary"; } | grep -qF -e "$token" -e hidden-store ||
    { echo "a secret was printed: $*"; exit 1; }
}
has() { grep -qF -- "$2" "$work/$1" || { echo "$1 does not say: $2"; cat "$work/$1"; exit 1; }; }

echo "the store's settings: none, some, all, and a crafted name"
run 0 PLACE_LISTS_HAS_APP_ID=false PLACE_LISTS_HAS_APP_KEY=false -- store
[[ ! -s "$work/output" && ! -s "$work/said" ]]
for some in "PLACE_LISTS_REPOSITORY=$repository" PLACE_LISTS_HAS_APP_ID=true PLACE_LISTS_HAS_APP_KEY=true; do
  run 1 "$some" -- store
  has said 'not all are set'
  [[ ! -s "$work/output" ]]
done
both=(PLACE_LISTS_HAS_APP_ID=true PLACE_LISTS_HAS_APP_KEY=true)
run 0 "${both[@]}" PLACE_LISTS_REPOSITORY=$repository -- store
[[ "$(cat "$work/output")" == $'owner=someone\nname=hidden-store' ]]
has said '::add-mask::hidden-store'
for bad in hidden-store someone/hidden-store/more $'someone/hidden-store\nname=x'; do
  run 1 "${both[@]}" PLACE_LISTS_REPOSITORY="$bad" -- store
  [[ ! -s "$work/output" ]]
done

echo "no store: the build goes on and says so"
run 0 _=_ -- fetch "$work/none"
has said '::warning::This build has no place lists'
has summary 'No place lists in this build'
[[ ! -s "$work/env" && ! -e "$work/none" ]]

echo "half a store is a mistake"
run 1 PLACE_LISTS_TOKEN=$token -- fetch "$work/half"
has said 'one of them is not set'
run 1 PLACE_LISTS_REPOSITORY=$repository -- fetch "$work/half"
has said 'one of them is not set'

echo "the list is fetched"
run 0 PLACE_LISTS_TOKEN=$token PLACE_LISTS_REPOSITORY=$repository -- fetch "$work/lists"
[[ "$(cat "$work/lists/xx.places")" == 'made-up list' ]]
has env "TAURI_PLACE_LISTS=$work/lists"

echo "a wrong token, a missing file, a file of another size and a crafted name fail"
run 1 PLACE_LISTS_TOKEN=ghp_other PLACE_LISTS_REPOSITORY=$repository -- fetch "$work/wrong"
run 1 PLACE_LISTS_TOKEN=$token PLACE_LISTS_REPOSITORY=someone/other -- fetch "$work/wrong"
run 1 PLACE_LISTS_TOKEN=$token PLACE_LISTS_REPOSITORY=$'someone/x"\nurl = "file:///etc/hostname' -- fetch "$work/wrong"
table 13
run 1 PLACE_LISTS_TOKEN=$token PLACE_LISTS_REPOSITORY=$repository -- fetch "$work/wrong"
[[ ! -s "$work/env" ]]
table 12

echo "an app without the list it should have fails"
mkdir -p "$work/ipa/Payload/Made.app"
printf 'code %s code' "$sha256" >"$work/ipa/Payload/Made.app/made"
(cd "$work/ipa" && python3 -m zipfile -c with.ipa Payload && printf 'code' >Payload/Made.app/made && python3 -m zipfile -c without.ipa Payload)
run 0 _=_ -- check "$work/ipa/with.ipa"
has summary '- XX, release 2026-10'
run 1 _=_ -- check "$work/ipa/without.ipa"

echo "a table that cannot be read, or names no list, fails"
for bad in '{"lists": [' '{}' '{"lists": []}'; do
  echo "$bad" >"$work/table.json"
  run 1 _=_ -- check "$work/ipa/with.ipa"
  has said 'place-lists.json could not be read'
  run 1 PLACE_LISTS_TOKEN=$token PLACE_LISTS_REPOSITORY=$repository -- fetch "$work/bad"
  has said 'place-lists.json could not be read'
  [[ ! -s "$work/env" ]]
done

echo "place lists: passed"
