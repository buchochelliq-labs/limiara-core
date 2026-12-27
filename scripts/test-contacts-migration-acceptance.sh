#!/usr/bin/env bash
# ADR 0035 slices 3 to 5: one acceptance journey proving the Contacts v1 API
# behaves the same for a workspace on Contacts' own store and for the same
# workspace once it has moved to the object engine, and again after it is
# handed back.
#
# The journey writes people, organisations and a custom field through v1 on a
# legacy workspace, moves it with the administrator route (dry run, copy,
# verification, cutover), reads everything back unchanged through v1 and the
# engine's own routes, runs the v1 journey again on the engine (writes,
# conflicts, the recycle bin, definitions, permissions, `/activity`, the
# deprecation headers and the translated v1 events), checks the Activities
# allowlist entries that joined at cutover, and finally rolls the workspace
# back and reads the engine-era writes from Contacts' store.
#
# The production `api` and `worker` binaries run against a disposable
# PostgreSQL cluster (scripts/local-postgres.sh) and JetStream
# (scripts/local-nats.sh). The test touches the database directly only to
# seed sessions, set the role's permissions and read the outbox.
set -Eeuo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repository_root"

work_root="$repository_root/target/contacts-migration-acceptance"
api_port="${PLATFORM_ACCEPTANCE_API_PORT:-18093}"
worker_port="${PLATFORM_ACCEPTANCE_WORKER_PORT:-18094}"
tenant="018f0000-0000-7000-8000-000000000001"
other_tenant="018f0000-0000-7000-8000-000000000002"
member="018f0000-0000-7000-8000-000000000101"
member_role="018f0000-0000-7000-8000-000000000201"
viewer="018f0000-0000-7000-8000-000000000102"
other_role="018f0000-0000-7000-8000-000000000291"
api_base="http://127.0.0.1:${api_port}"
workspace="$api_base/api/v1/workspaces/$tenant"
contacts="$workspace/contacts"
migration="$contacts/migration"
member_token="contacts-migration-acceptance-member"
viewer_token="contacts-migration-acceptance-viewer"
api_pid=""
worker_pid=""
nats_started=false
postgres_started=false

log() { printf '== %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

cleanup() {
  status=$?
  trap - EXIT
  [[ -n "$api_pid" ]] && kill "$api_pid" 2>/dev/null || true
  [[ -n "$worker_pid" ]] && kill "$worker_pid" 2>/dev/null || true
  wait 2>/dev/null || true
  if (( status != 0 )); then
    for file in "$work_root"/*.log; do
      [[ -f "$file" ]] || continue
      printf '\n--- %s (tail)\n' "$file" >&2
      tail -n 60 "$file" >&2
    done
  fi
  $nats_started && bash scripts/local-nats.sh stop
  $postgres_started && bash scripts/local-postgres.sh stop
  exit "$status"
}
trap cleanup EXIT

rm -rf "$work_root"
mkdir -p "$work_root"
log "building api and worker"
cargo build --locked -p api -p worker --bins
if [[ -z "${PLATFORM_TEST_NATS_URL:-}" ]]; then
  eval "$(bash scripts/local-nats.sh start)"
  nats_started=true
fi
eval "$(bash scripts/local-postgres.sh start)"
postgres_started=true

sql() {
  psql "$PLATFORM_TEST_BOOTSTRAP_DATABASE_URL" --no-psqlrc --set=ON_ERROR_STOP=1 \
    --tuples-only --no-align --quiet "$@"
}

hash_token() { printf '%s' "$1" | sha256sum | awk '{print $1}'; }

# The seeded member holds the Contacts and plugin-management permissions; the
# viewer belongs to the workspace with no role.
sql --command="
  INSERT INTO role_permissions (tenant_id, role_id, permission_id)
  SELECT '$tenant', '$member_role', id FROM permissions
  WHERE id IN ('contacts.people.read', 'contacts.people.write',
    'contacts.organisations.read', 'contacts.organisations.write',
    'contacts.people.custom-fields.read', 'contacts.organisations.custom-fields.read',
    'contacts.settings.manage', 'platform.plugins.manage')
  ON CONFLICT DO NOTHING;
  INSERT INTO roles (tenant_id, id, name) VALUES ('$other_tenant', '$other_role', 'Contacts editor');
  INSERT INTO role_permissions (tenant_id, role_id, permission_id)
  SELECT '$other_tenant', '$other_role', id FROM permissions
  WHERE id IN ('contacts.people.read', 'contacts.people.write',
    'contacts.organisations.read', 'contacts.organisations.write', 'platform.plugins.manage');
  INSERT INTO memberships (tenant_id, user_id) VALUES ('$other_tenant', '$member') ON CONFLICT DO NOTHING;
  INSERT INTO user_roles (tenant_id, user_id, role_id) VALUES ('$other_tenant', '$member', '$other_role');
  INSERT INTO users (id, display_name) VALUES ('$viewer', 'Viewer');
  INSERT INTO memberships (tenant_id, user_id) VALUES ('$tenant', '$viewer');
  INSERT INTO sessions (id, token_hash, user_id, expires_at) VALUES
    ('018f0000-0000-7000-8000-000000000621', '$(hash_token "$member_token")', '$member', now() + interval '2 hours'),
    ('018f0000-0000-7000-8000-000000000622', '$(hash_token "$viewer_token")', '$viewer', now() + interval '2 hours');"

service_env=(
  PLATFORM_DEFAULT_CONFIG_FILE="$repository_root/config/default.yml"
  PLATFORM__PLATFORM__NATS__URL="$PLATFORM_TEST_NATS_URL"
  PLATFORM__PLATFORM__WORKER__TENANT_DATABASE_URL="$PLATFORM_TEST_DATABASE_URL"
  PLATFORM__PLATFORM__WORKER__RECONCILE_INTERVAL_MS=300
  PLATFORM__PLATFORM__WORKER__JOB_POLL_INTERVAL_MS=200
  PLATFORM__PLATFORM__WORKER__CONSUMER_RETRY_DELAY_MS=200
  PLATFORM__PLATFORM__NATS__OUTBOX__POLL_INTERVAL_MS=100
  PLATFORM__PLATFORM__MIGRATIONS__CUTOVER_ENABLED=true
  PLATFORM__PLATFORM__SERVICES__API_BIND="127.0.0.1:$api_port"
  PLATFORM__PLATFORM__SERVICES__WORKER_BIND="127.0.0.1:$worker_port"
  RUST_LOG="${RUST_LOG:-info}"
)
env "${service_env[@]}" PLATFORM__PLATFORM__DATABASE__URL="$PLATFORM_TEST_DATABASE_URL" \
  target/debug/api >>"$work_root/api.log" 2>&1 &
api_pid=$!
env "${service_env[@]}" PLATFORM__PLATFORM__DATABASE__URL="$PLATFORM_TEST_WORKER_DATABASE_URL" \
  target/debug/worker >>"$work_root/worker.log" 2>&1 &
worker_pid=$!

# wait_until <seconds> <description> <command...>
wait_until() {
  local seconds=$1 description=$2
  shift 2
  local deadline=$((SECONDS + seconds))
  until "$@" >/dev/null 2>&1; do
    (( SECONDS < deadline )) || fail "timed out waiting for $description"
    sleep 0.2
  done
}
ready() { [[ "$(curl --max-time 5 --silent --output /dev/null --write-out '%{http_code}' "$1")" == 200 ]]; }
wait_until 60 "the api" ready "$api_base/health/ready"
wait_until 60 "the worker" ready "http://127.0.0.1:$worker_port/health/ready"

member_cookie="Cookie: platform_session=$member_token"
viewer_cookie="Cookie: platform_session=$viewer_token"
body="$work_root/body.json"
headers="$work_root/headers.txt"
correlation=""

# call <cookie> <method> <url> [json]: prints the status; the body is in
# $body and the headers in $headers. A set $correlation is sent as the
# request's correlation id.
call() {
  local args=(--max-time 60 --silent --output "$body" --dump-header "$headers"
    --write-out '%{http_code}' --header "$1" --request "$2" "$3")
  [[ -n "$correlation" ]] && args+=(--header "x-request-id: $correlation")
  [[ $# -ge 4 ]] && args+=(--header 'Content-Type: application/json' --data "$4")
  curl "${args[@]}"
}
expect() {
  local expected=$1 actual=$2 description=$3
  [[ "$actual" == "$expected" ]] || fail "$description: expected HTTP $expected, got $actual: $(cat "$body")"
}
field() { jq -r "$1" "$body" || fail "jq $1 on: $(cat "$body")"; }
check() { [[ "$(field "$1")" == true ]] || fail "$2: $(cat "$body")"; }
header() { grep -i "^$1:" "$headers" | head -n 1 | cut -d' ' -f2- | tr -d '\r'; }

# What v1 says about a record, without the stamps a read refreshes.
person_view='{id, version, full_name, email, telephone, organisation_id, tags, custom_fields, is_deleted, archived_at, deleted_at, created_at, updated_at}'
organisation_view='{id, version, name, email, telephone, custom_fields, is_deleted, archived_at, deleted_at, created_at, updated_at}'

log "Contacts and Activities are enabled for the workspace"
for plugin in platform.contacts platform.activities; do
  status=$(call "$member_cookie" POST "$workspace/plugins/$plugin/enable")
  [[ "$status" == 200 || "$status" == 409 ]] || fail "enable $plugin: HTTP $status: $(cat "$body")"
done

log "legacy: the v1 journey on Contacts' own store"
expect 200 "$(call "$member_cookie" GET "$migration")" "migration status"
[[ "$(field '.data.phase')" == legacy ]] || fail "starts legacy: $(cat "$body")"
expect 201 "$(call "$member_cookie" POST "$contacts/custom-fields" '{
  "applies_to":"person","api_name":"tier__c","label":"Tier","field_type":"select",
  "indexed":true,"options":["gold","silver","bronze"],
  "validation_schema":{},"data_classification":"personal",
  "purpose":"Customer relationship management","retention_days":365,"encrypted":false}')" "create tier"
definition_id=$(field '.id')
# The engine keeps text, email, phone, URL and number values unique.
expect 201 "$(call "$member_cookie" POST "$contacts/custom-fields" '{
  "applies_to":"person","api_name":"member_code__c","label":"Member code","field_type":"text",
  "unique_per_tenant":true,"indexed":true,"validation_schema":{},"data_classification":"internal","purpose":"Membership"}')" "create member code"
expect 201 "$(call "$member_cookie" POST "$contacts/organisations" \
  '{"name":"Northstar Labs","email":"hello@northstar.example","telephone":"+44 20 7946 0000","custom_fields":{}}')" "create organisation"
organisation_id=$(field '.id')
[[ "$organisation_id" == org* ]] || fail "organisation id: $organisation_id"
expect 201 "$(call "$member_cookie" POST "$contacts/people" "{
  \"full_name\":\"Ada Lovelace\",\"email\":\"ada@northstar.example\",\"telephone\":\"+44 20 7946 0001\",
  \"organisation_id\":\"$organisation_id\",\"tags\":[\"founder\"],\"custom_fields\":{\"tier__c\":\"gold\",\"member_code__c\":\"M-1\"}}")" "create ada"
ada=$(field '.id')
[[ "$ada" == per* ]] || fail "person id: $ada"
expect 201 "$(call "$member_cookie" POST "$contacts/people" \
  '{"full_name":"Grace Hopper","email":"grace@example.test","custom_fields":{"tier__c":"silver"}}')" "create grace"
grace=$(field '.id')
expect 201 "$(call "$member_cookie" POST "$contacts/people" \
  '{"full_name":"Linus Torvalds","email":"linus@example.test","custom_fields":{"tier__c":"bronze"}}')" "create linus"
linus=$(field '.id')
expect 200 "$(call "$member_cookie" PUT "$contacts/people/$ada" "{
  \"expected_version\":1,\"full_name\":\"Ada Byron\",\"email\":\"ada@northstar.example\",
  \"organisation_id\":\"$organisation_id\",\"tags\":[\"founder\",\"analyst\"],\"custom_fields\":{\"tier__c\":\"gold\",\"member_code__c\":\"M-1\"}}")" "update ada"
check '.version == 2' "ada version"
expect 200 "$(call "$member_cookie" DELETE "$contacts/people/$linus?expected_version=1")" "delete linus"
[[ -z "$(header Deprecation)" ]] || fail "a legacy workspace carries no Deprecation header"
expect 200 "$(call "$member_cookie" GET "$workspace/ui/contributions")" "legacy navigation"
[[ "$(jq -r '.navigation[] | select(.id == "contacts") | .route' "$body")" == /contacts ]] || fail "legacy People open the Contacts pages: $(cat "$body")"
expect 200 "$(call "$member_cookie" GET "$contacts/people?limit=1&sort=name&direction=asc")" "legacy list page"
legacy_cursor=$(field '.next_cursor')
[[ "$legacy_cursor" != null ]] || fail "legacy list has a next page: $(cat "$body")"

# What the records look like before the move.
snapshot() {
  expect 200 "$(call "$member_cookie" GET "$contacts/people/$ada")" "read ada"
  jq -S "$person_view" "$body" >"$work_root/$1-ada.json"
  expect 200 "$(call "$member_cookie" GET "$contacts/people/$grace")" "read grace"
  jq -S "$person_view" "$body" >"$work_root/$1-grace.json"
  expect 200 "$(call "$member_cookie" GET "$contacts/people/$linus?include_deleted=true")" "read deleted linus"
  jq -S "$person_view" "$body" >"$work_root/$1-linus.json"
  expect 200 "$(call "$member_cookie" GET "$contacts/organisations/$organisation_id")" "read organisation"
  jq -S "$organisation_view" "$body" >"$work_root/$1-organisation.json"
  expect 200 "$(call "$member_cookie" GET "$contacts/people?sort=name&direction=asc")" "list people"
  jq -S '[.data[].id]' "$body" >"$work_root/$1-people.json"
  expect 200 "$(call "$member_cookie" GET "$contacts/custom-fields/person")" "list definitions"
  jq -S '[(if type == "array" then . else .data end)[] | {id, api_name, label, field_type, options, unique_per_tenant, version}]' \
    "$body" >"$work_root/$1-definitions.json"
}
snapshot legacy

log "the administrator moves the workspace: dry run, copy, verification"
expect 403 "$(call "$viewer_cookie" GET "$migration")" "viewer status"
for action in dry_run start catch_up verify cutover rollback; do
  expect 403 "$(call "$viewer_cookie" POST "$migration" "{\"action\":\"$action\"}")" "viewer $action"
  [[ "$(field '.code')" == auth.permission_denied ]] || fail "viewer $action code: $(cat "$body")"
done
expect 200 "$(call "$member_cookie" POST "$migration" '{"action":"dry_run"}')" "dry run"
check '(.data.blockers | length) == 0' "nothing blocks the move"
expect 200 "$(call "$member_cookie" POST "$migration" '{"action":"start"}')" "first copy"
expect 200 "$(call "$member_cookie" GET "$migration")" "status after copy"
[[ "$(field '.data.phase')" == copied ]] || fail "copied: $(cat "$body")"
# A write between the copy and the cutover reaches the engine by the final pass.
expect 200 "$(call "$member_cookie" PUT "$contacts/people/$grace" \
  '{"expected_version":1,"full_name":"Grace Brewster Hopper","email":"grace@example.test","custom_fields":{"tier__c":"silver"}}')" "update grace while copied"
expect 200 "$(call "$member_cookie" POST "$migration" '{"action":"catch_up"}')" "catch up"
expect 200 "$(call "$member_cookie" POST "$migration" '{"action":"verify"}')" "verify"
snapshot copied

log "cutover hands the workspace to the engine"
expect 200 "$(call "$member_cookie" POST "$migration" '{"action":"cutover"}')" "cutover"
cp "$body" "$work_root/cutover.json"
check '[.data.joined[]? | select(.object | startswith("platform.activities:"))] | length > 0' \
  "the Activities allowlist entries joined at cutover"
check '[.data.joined[] | .target] | index("platform.contacts:person") != null' "Person joined a related-to field"
expect 200 "$(call "$member_cookie" GET "$migration")" "status after cutover"
[[ "$(field '.data.phase')" == engine ]] || fail "engine phase: $(cat "$body")"

log "engine: what v1 wrote before the move reads back unchanged"
snapshot engine
for part in ada grace linus organisation people definitions; do
  diff -u "$work_root/copied-$part.json" "$work_root/engine-$part.json" >&2 ||
    fail "$part differs after cutover"
done
expect 200 "$(call "$member_cookie" GET "$contacts/people/$ada")" "read ada on the engine"
[[ "$(header Deprecation)" == @* ]] || fail "Deprecation header: $(cat "$headers")"
[[ -n "$(header Sunset)" ]] || fail "Sunset header: $(cat "$headers")"
expect 400 "$(call "$member_cookie" GET "$contacts/people?limit=1&sort=name&direction=asc&cursor=$legacy_cursor")" "a cursor from before cutover"
[[ "$(field '.code')" == contacts.cursor_invalid ]] || fail "cursor code: $(cat "$body")"

log "legacy navigation opened the Contacts pages; the engine opens the generic ones"
nav_route() { jq -r --arg id "$1" '.navigation[] | select(.id == $id) | .route' "$body"; }
expect 200 "$(call "$member_cookie" GET "$workspace/ui/contributions")" "navigation on the engine"
[[ "$(nav_route contacts)" == /o/platform.contacts:person && "$(nav_route contacts-organisations)" == /o/platform.contacts:organisation ]] ||
  fail "People and Organisations open the engine pages: $(cat "$body")"
[[ "$(field '.revision')" == *.engine-pages ]] || fail "the revision moves with the pages: $(cat "$body")"
[[ "$(jq -r '.navigation[] | select(.id == "contacts") | .label' "$body")" == People ]] || fail "the entry keeps its label"

log "engine: the same records through the engine's own routes"
expect 200 "$(call "$member_cookie" GET "$workspace/objects/platform.contacts:person/records/$ada")" "engine read"
[[ "$(field '.name')" == "Ada Byron" && "$(field '.version')" == 2 ]] || fail "engine record: $(cat "$body")"
# The engine conceals an object a member may not read.
expect 404 "$(call "$viewer_cookie" GET "$workspace/objects/platform.contacts:person/records/$ada")" "viewer engine read"
[[ "$(field '.code')" == resource.unavailable ]] || fail "concealed: $(cat "$body")"
expect 200 "$(call "$member_cookie" GET "$workspace/objects/platform.activities:task")" "describe task"
check '[.fields[] | select(.field_type == "related_to") | .reference_objects[]?] | index("platform.contacts:person") != null' \
  "Task's related-to field lists Person"

log "engine: the v1 journey"
expect 403 "$(call "$viewer_cookie" GET "$contacts/people")" "viewer list"
correlation="018f2901-0000-7000-8000-000000000001"
expect 201 "$(call "$member_cookie" POST "$contacts/people" "{
  \"full_name\":\"Katherine Johnson\",\"email\":\"katherine@example.test\",
  \"organisation_id\":\"$organisation_id\",\"tags\":[\"orbit\"],\"custom_fields\":{\"tier__c\":\"bronze\"}}")" "create on the engine"
katherine=$(field '.id')
correlation=""
[[ "$katherine" == per* ]] || fail "engine person id: $katherine"
check ".version == 1 and .organisation_id == \"$organisation_id\" and .tags == [\"orbit\"] and .custom_fields.tier__c == \"bronze\"" \
  "created person"
expect 400 "$(call "$member_cookie" POST "$contacts/people" '{"full_name":"Wrong Tier","custom_fields":{"tier__c":42}}')" "typed value"
expect 400 "$(call "$member_cookie" POST "$contacts/people" '{"full_name":"Duplicate Code","custom_fields":{"member_code__c":"M-1"}}')" "unique value"
update="{\"expected_version\":2,\"full_name\":\"Augusta Ada King\",\"email\":\"ada@northstar.example\",\"organisation_id\":\"$organisation_id\",\"tags\":[\"founder\"],\"custom_fields\":{\"tier__c\":\"gold\",\"member_code__c\":\"M-1\"}}"
expect 200 "$(call "$member_cookie" PUT "$contacts/people/$ada" "$update")" "update on the engine"
check '.version == 3 and .full_name == "Augusta Ada King" and .tags == ["founder"]' "updated person"
expect 409 "$(call "$member_cookie" PUT "$contacts/people/$ada" "$update")" "stale version"
[[ "$(field '.code')" == contacts.version_conflict ]] || fail "conflict code: $(cat "$body")"
expect 200 "$(call "$member_cookie" GET "$contacts/people?limit=2&sort=name&direction=asc")" "engine page one"
page_one=$(jq -c '[.data[].full_name]' "$body")
cursor=$(field '.next_cursor')
[[ "$page_one" == '["Augusta Ada King","Grace Brewster Hopper"]' && "$cursor" != null ]] || fail "page one: $(cat "$body")"
expect 200 "$(call "$member_cookie" GET "$contacts/people?limit=2&sort=name&direction=asc&cursor=$cursor")" "engine page two"
check '[.data[].full_name] == ["Katherine Johnson"]' "page two"
expect 404 "$(call "$member_cookie" GET "$contacts/people/$linus")" "deleted before the move"
expect 200 "$(call "$member_cookie" GET "$contacts/people?status=deleted")" "recycle bin"
check "[.data[].id] == [\"$linus\"]" "the recycle bin holds the person deleted before the move"
expect 200 "$(call "$member_cookie" POST "$contacts/people/$linus/undelete?expected_version=2")" "undelete on the engine"
check '.version == 3 and .is_deleted == false and .deleted_at == null' "undeleted person"
expect 200 "$(call "$member_cookie" POST "$contacts/organisations/$organisation_id/archive?expected_version=1")" "archive organisation"
expect 200 "$(call "$member_cookie" GET "$contacts/people/$ada")" "person keeps an archived organisation"
check ".organisation_id == \"$organisation_id\"" "relationship kept"
expect 200 "$(call "$member_cookie" GET "$contacts/people/$ada/activity")" "activity"
check '(.data | length) >= 2' "the activity lists the writes before and after the move"

log "engine: definitions are the engine's custom fields"
version=$(jq -r '.[] | select(.api_name == "tier__c") | .version' "$work_root/engine-definitions.json")
expect 200 "$(call "$member_cookie" PUT "$contacts/custom-fields/definitions/$definition_id" "{
  \"expected_version\":$version,\"label\":\"Customer tier\",\"required\":false,\"unique_per_tenant\":false,\"indexed\":true,
  \"options\":[\"gold\",\"silver\",\"bronze\",\"platinum\"],\"validation_schema\":{},
  \"data_classification\":\"personal\",\"purpose\":\"Customer relationship management\",
  \"retention_days\":365,\"encrypted\":false}")" "update definition on the engine"
check '.label == "Customer tier" and (.options | index("platinum")) != null' "updated definition"
expect 200 "$(call "$member_cookie" GET "$workspace/objects/platform.contacts:person")" "describe person"
check '[.fields[] | select(.api_name == "custom:tier") | .label] == ["Customer tier"]' "the engine field changed"
expect 200 "$(call "$member_cookie" PUT "$contacts/people/$grace" \
  '{"expected_version":2,"full_name":"Grace Brewster Hopper","email":"grace@example.test","custom_fields":{"tier__c":"platinum"}}')" "use the new option"

log "engine: v1 events are announced from the engine's changes"
# The worker translates the engine's record event into the v1 event, with
# the request's correlation, the engine event as its causation, and the
# public id and version as its payload.
v1_event_announced() {
  [[ "$(sql --set=correlation="$1" --set=type="$2" --set=entity="$3" --set=tenant="$tenant" <<'SQL'
SELECT count(*) FROM outbox
WHERE tenant_id = :'tenant'::uuid
  AND event_type = :'type'
  AND envelope->>'source_plugin' = 'platform.contacts'
  AND envelope->>'correlation_id' = :'correlation'
  AND envelope->>'causation_id' = (
    SELECT engine.envelope->>'id' FROM outbox AS engine
    WHERE engine.tenant_id = :'tenant'::uuid
      AND engine.event_type = 'platform.objects.record-created.v1'
      AND engine.envelope->>'correlation_id' = :'correlation'
      AND engine.envelope->'payload'->>'entity_id' = :'entity')
  AND envelope->'payload'->>'entity_id' = :'entity'
  AND (envelope->'payload'->>'version')::bigint = 1;
SQL
  )" -ge 1 ]]
}
wait_until 30 "the person-created v1 event" v1_event_announced \
  "018f2901-0000-7000-8000-000000000001" platform.contacts.person-created.v1 "$katherine"

log "records stay in their own workspace"
# The member also works in a second workspace, moved to the engine too, with
# a person of its own. Public ids are numbered per workspace, so that person
# shares Ada's id and the same id reads that workspace's own record, while an
# id it has not issued answers as unknown, through v1 and the engine alike.
other="$api_base/api/v1/workspaces/$other_tenant"
status=$(call "$member_cookie" POST "$other/plugins/platform.contacts/enable")
[[ "$status" == 200 || "$status" == 409 ]] || fail "enable Contacts in the other workspace: HTTP $status: $(cat "$body")"
expect 201 "$(call "$member_cookie" POST "$other/contacts/people" '{"full_name":"Mary Jackson","custom_fields":{}}')" "a person in the other workspace"
mary=$(field '.id')
for action in dry_run start cutover; do
  expect 200 "$(call "$member_cookie" POST "$other/contacts/migration" "{\"action\":\"$action\"}")" "other workspace $action"
done
expect 200 "$(call "$member_cookie" GET "$other/contacts/migration")" "other workspace status"
[[ "$(field '.data.phase')" == engine ]] || fail "the other workspace is on the engine: $(cat "$body")"
expect 200 "$(call "$member_cookie" GET "$other/objects/platform.contacts:person/records/$mary")" "its own person on the engine"
[[ "$(field '.name')" == "Mary Jackson" ]] || fail "own engine record: $(cat "$body")"
[[ "$mary" == "$ada" ]] || fail "public ids are numbered per workspace: $mary, $ada"
expect 200 "$(call "$member_cookie" GET "$other/contacts/people/$mary")" "its own person through v1"
[[ "$(field '.full_name')" == "Mary Jackson" ]] || fail "own v1 record: $(cat "$body")"
[[ -n "$(header Deprecation)" ]] || fail "the other workspace's v1 is served by the engine"
expect 404 "$(call "$member_cookie" GET "$other/objects/platform.contacts:person/records/$katherine")" "another workspace's engine path"
[[ "$(field '.code')" == records.not_found || "$(field '.code')" == resource.unavailable ]] || fail "unknown on the engine path: $(cat "$body")"
expect 404 "$(call "$member_cookie" GET "$other/contacts/people/$katherine")" "another workspace's v1 path"
[[ "$(field '.code')" == contacts.record_not_found ]] || fail "unknown through v1: $(cat "$body")"
expect 200 "$(call "$member_cookie" GET "$other/contacts/people")" "the other workspace's list"
check "[.data[].id] == [\"$mary\"]" "the other workspace lists only its own person"
expect 404 "$(call "$viewer_cookie" GET "$other/contacts/people/$ada")" "a non-member"
[[ "$(field '.code')" == workspace.not_found ]] || fail "non-member concealed: $(cat "$body")"

log "a workspace that arranged the Contacts pages keeps them, in its navigation and its apps"
app_routes() {
  jq -r '[.apps[] | select(.id == "platform.fieldservice:jobs") | .items[]
    | select((.object // "") | startswith("platform.contacts:")) | .route] | join(" ")' "$body"
}
expect 200 "$(call "$member_cookie" POST "$workspace/plugins/platform.fieldservice/enable")" "enable Field Service, whose app lists customers"
expect 200 "$(call "$member_cookie" GET "$workspace/ui/contributions")" "apps on the engine"
[[ "$(app_routes)" == "/o/platform.contacts:person /o/platform.contacts:organisation" ]] ||
  fail "the app opens the engine pages: $(jq -c .apps "$body")"
engine_revision=$(field '.revision')
expect 200 "$(call "$member_cookie" PUT "$workspace/extensions/layout?resource=platform.contacts.person" \
  '{"expected_revision":0,"arranged":[],"placements":[]}')" "save a person layout"
expect 200 "$(call "$member_cookie" GET "$workspace/ui/contributions")" "navigation with a layout"
[[ "$(nav_route contacts)" == /contacts && "$(nav_route contacts-organisations)" == /contacts/organisations ]] ||
  fail "an arranged workspace keeps the Contacts pages: $(cat "$body")"
[[ "$(app_routes)" == "/contacts /contacts/organisations" ]] ||
  fail "so does an app that lists them: $(jq -c .apps "$body")"
[[ "$(field '.revision')" != "$engine_revision" ]] || fail "the revision moves with the pages"
# The other workspace arranged nothing.
expect 200 "$(call "$member_cookie" GET "$other/ui/contributions")" "the other workspace's navigation"
[[ "$(nav_route contacts)" == /o/platform.contacts:person ]] || fail "the other workspace opens the engine pages: $(cat "$body")"

log "rollback hands the workspace back to Contacts' store"
expect 200 "$(call "$member_cookie" POST "$migration" '{"action":"rollback"}')" "rollback"
expect 200 "$(call "$member_cookie" GET "$migration")" "status after rollback"
[[ "$(field '.data.phase')" == legacy ]] || fail "legacy again: $(cat "$body")"
expect 200 "$(call "$member_cookie" GET "$contacts/people/$katherine")" "a person created on the engine"
[[ -z "$(header Deprecation)" ]] || fail "no Deprecation header after rollback"
check_contacts_navigation() {
  expect 200 "$(call "$member_cookie" GET "$workspace/ui/contributions")" "navigation after rollback"
  [[ "$(nav_route contacts)" == /contacts && "$(field '.revision')" != *.engine-pages ]] || fail "Contacts pages again: $(cat "$body")"
}
check ".full_name == \"Katherine Johnson\" and .version == 1 and .custom_fields.tier__c == \"bronze\"" "person copied back"
expect 200 "$(call "$member_cookie" GET "$contacts/people/$ada")" "ada after rollback"
check '.full_name == "Augusta Ada King" and .version == 3' "update copied back"
expect 200 "$(call "$member_cookie" GET "$contacts/people/$grace")" "grace after rollback"
check '.custom_fields.tier__c == "platinum"' "the new option copied back"
expect 200 "$(call "$member_cookie" GET "$contacts/people/$linus")" "linus after rollback"
check '.is_deleted == false' "undelete copied back"
expect 200 "$(call "$member_cookie" PUT "$contacts/people/$katherine" "{
  \"expected_version\":1,\"full_name\":\"Katherine Coleman Johnson\",\"email\":\"katherine@example.test\",
  \"tags\":[\"orbit\"],\"custom_fields\":{\"tier__c\":\"bronze\"}}")" "write on Contacts' store again"
# Contacts links people to active organisations only, and this one was
# archived on the engine.
check '.version == 2 and .organisation_id == null' "versions continue"

check_contacts_navigation

log "contacts migration acceptance passed"
