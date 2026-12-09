# Contacts API

**Status:** experimental authenticated workspace API

The Contacts plugin owns durable people, organisations, and tenant-defined
custom fields. Every route is scoped beneath
`/api/v1/workspaces/{workspace_id}/contacts`, requires membership plus the
relevant Contacts permission, and returns `404` when the workspace or record
must be concealed.

## Authorisation

The workspace boundary derives the caller's tenant and permissions from an
active membership. The same membership-derived context is mandatory inside the
Contacts service, so a native caller cannot invoke a service method with only a
tenant identifier and bypass route policy. Permission checks run before input
validation, identifier parsing, or storage access.

| Operations | Required permission |
| --- | --- |
| List and read people, including the experimental OData projection | `contacts.people.read` |
| Create, update, and archive people | `contacts.people.write` |
| List and read organisations | `contacts.organisations.read` |
| Create, update, and archive organisations | `contacts.organisations.write` |
| List, read, create, update, disable, and archive custom-field definitions | `contacts.settings.manage`; on the object engine, `customise` on the object with read access to its records (see below) |
| Read and run the move to the object engine (`/contacts/migration`) | `platform.plugins.manage` |

A request without a valid session returns `401 auth.unauthenticated`. A valid
session without membership receives the same `404 workspace.not_found` response
as an unknown workspace. An active member who lacks the operation permission
receives `403 auth.permission_denied`; the response does not disclose the
missing permission or whether a record exists. Forced PostgreSQL row-level
security remains a backstop if an application query omits its tenant predicate.

## People and organisations

People support `GET` and `POST` on `/people`, plus `GET`, `PUT`, and `DELETE`
on `/people/{id}` and `POST` on `/people/{id}/archive` and
`/people/{id}/undelete`. Organisations expose the same operations on
`/organisations`. IDs use caller-safe `per...` and `org...` public identifiers;
database UUIDs and tenant IDs are never serialized.

Updates are full replacements and require `expected_version` in the JSON body.
Archive, delete and undelete take `?expected_version={version}`. A stale
version returns `409` with code `contacts.version_conflict`.

Archiving and deleting are different:

- **Archive** (`POST .../archive`) keeps a record that is no longer active.
  Archived records remain available by ID and through `status=archived` or
  `status=all`, while lists default to active records. Archiving an
  organisation retains the historical link from its people, but new links to
  that organisation are rejected.
- **Delete** (`DELETE .../{id}`) moves a record to the recycle bin, as
  Salesforce does ([ADR 0014](../adr/0014-standard-record-fields.md)). A
  deleted record returns `404` from reads, updates, archive, activity and
  extension writes, and is left out of every list except `status=deleted`.
  `GET .../{id}?include_deleted=true` reads it, and `POST .../undelete`
  restores it. The worker removes records permanently 15 days after they
  were deleted; people linked to a purged organisation lose the link. A
  deleted record keeps its unique custom-field values, so undeleting it can
  never collide. Before #290, `DELETE` archived; archive now has its own
  route.

### Standard record fields

Every person and organisation response carries the kernel's standard record
fields ([ADR 0014](../adr/0014-standard-record-fields.md)):

| Field | Meaning |
| --- | --- |
| `id` | Public identifier (`per...`, `org...`). |
| `name` | Display name: a person's `full_name`, an organisation's `name`. |
| `created_at`, `created_by` | When and by whom the record was created. |
| `updated_at`, `updated_by` | The last change a person made, and who made it. |
| `touched_at` | The last change of any kind, including system changes such as extension retention purges. Never earlier than `updated_at`. |
| `version` | Optimistic concurrency version. |
| `archived_at` | Archive time, or `null`. |
| `is_deleted`, `deleted_at` | Whether, and since when, the record is in the recycle bin. |

`created_by` and `updated_by` are `{ "id": "<user id>", "name": "<display
name>" }`. The name comes from the workspace's membership; a user who is no
longer a member keeps their `id` with `"name": null`. Records created before
these fields existed return `null` for both. Each reference links to the member's user
record at `GET /api/v1/workspaces/{workspace}/users/{id}`, which any member
of the workspace may read; users outside the workspace get `404`. On a device,
the record leaves out what the device does not hold (ADR 0024, "Offline
directory"). The acting member always comes
from the session; request bodies cannot set any standard field.

List routes accept these shared query parameters:

- `search` performs a case-insensitive name substring match.
- `email` performs a normalized exact email match.
- `organisation_id` filters people by a public organisation ID.
- `status` is `active`, `archived`, `all` (active and archived), or
  `deleted` (the recycle bin).
- `sort` is `name`, `created_at`, or `updated_at`; `direction` is `asc` or
  `desc`.
- `limit` is between 1 and 200; `cursor` continues the exact same query.

Responses use `{ "data": [...], "next_cursor": "..." }`. Cursors are random,
opaque, expire after one hour, and are bound to the workspace, resource, and
normalized query. Reusing one for another tenant or query returns
`contacts.cursor_invalid` without exposing a database position or identifier.

## Activity timeline

`GET /people/{id}/activity` and `GET /organisations/{id}/activity` return the
record's 50 most recent lifecycle entries, newest first, as
`{ "data": [{ "event_id", "action", "entity_version", "actor_id", "occurred_at" }] }`.
`action` is `created`, `updated`, or `archived`. Each route needs the matching
read permission, and an unknown or foreign ID returns the same `404` as
reading the record.

The timeline is a read model that the Contacts worker consumer
`platform.contacts.activity-timeline-v1` builds from the plugin's own events,
so it is eventually consistent: an entry appears after the outbox publishes
the event. It never stores personal attributes. While Contacts is disabled
for a workspace, events are not added to the timeline, and they are not
replayed after re-enable. Cursor pagination beyond the latest 50 entries is
planned with the Customer 360 work (#218).

Expired list cursors are removed per workspace by the hourly
`platform.contacts.list-cursor-cleanup-v1` job.

## Custom fields

Administrators create definitions with `POST /custom-fields`, list them with
`GET /custom-fields/{person|organisation}`, and read or update a definition at
`/custom-fields/definitions/{id}`. The `/disable` and `/archive` actions accept
`{ "expected_version": n }`.

Supported field types are text, textarea, email, phone, number, boolean, date,
datetime, select, multi-select, and JSON. Definitions can declare required and
tenant-unique values, select options, bounded validation rules, data
classification, processing purpose, retention, and an encryption requirement.
Sensitive fields must declare encryption. Disabled or archived definitions and
their stored values remain readable, but clients cannot change those values;
omitting them from a later update preserves the stored value.

## Extension values

Other plugins may add fields to people and organisations
([Extending other plugins](../plugins/extensions.md)). Every person and
organisation response carries an `extensions` object holding only the values
the caller may read from active extensions, keyed by field id such as
`example.loyalty.tier`.

`POST /people` and `PUT /people/{id}` also accept an `extensions` object, so
a form saves host fields and extension values in one transaction and one
record version; an invalid extension value rejects the whole request.

`PATCH /people/{id}/extensions` and `PATCH /organisations/{id}/extensions`
take `{ "expected_version": n, "values": { "<field id>": value } }`; `null`
clears a value. The route needs the record's read permission; the kernel
extension service checks each field's own write permission and validates
every value. Writes bump the record version and emit the record's `updated`
event without the values.

| Response | Meaning |
| --- | --- |
| `400 validation.failed` | `errors[].field` is the field id; codes include `extension.field_unknown`, `extension.value_type`, `extension.value_option`, `extension.value_too_long`, `extension.value_date` and `extension.values_too_large`. |
| `403 auth.permission_denied` | The caller can read but not write one of the fields. |
| `409 contacts.version_conflict` | The record changed, or is archived. |

Lists accept `extension_field` and `extension_value` together to keep records
whose field equals the value. Only fields the caller may read can be used, and
the filter is part of the cursor identity.

## Atomic mutation evidence

Every successful Contacts create, update, disable, or archive operation commits
the domain change, one audit record, and one versioned outbox event in the same
PostgreSQL transaction. A version conflict or failure while appending either
record rolls back the complete operation, so it leaves no audit or outbox row.
Callers never receive the underlying database error.

A valid UUID in `x-request-id` becomes the audit and event `correlation_id`.
The API generates an internal UUID when that header is absent or invalid. The
authenticated membership supplies the tenant and `actor_id`; direct HTTP
mutations have a null `causation_id`. Audit metadata includes the resulting
entity ID and version plus the `event_id` that links it to the outbox envelope.

Contacts event payloads are deliberately bounded. Person and organisation
events contain only `entity_id` and `version`. Custom-field definition events
add `applies_to`. Names, email addresses, telephone numbers, tags, custom-field
values, labels, options, validation rules, purposes, and other private record
state are excluded. See the [events reference](./events.md) for the experimental
event names and envelope contract; durable broker publication remains planned.

Validation failures use `400 validation.failed` with an `errors` array whose
entries contain stable `field`, `code`, and `detail` properties. Storage faults
return a generic `503 contacts.unavailable` response and do not disclose SQL or
tenant details.

While a workspace's records move to the object engine, Contacts writes pause:
creates, updates, archives, deletions, restores from the recycle bin,
extension-value writes and custom-field definition writes answer `503
contacts.migrating` with a `Retry-After` header, normally for seconds, while
reads go on. A retried write is served by the engine once the move is done.

## Moving to the object engine

**Status:** experimental; see slice 5 of
[ADR 0035](../adr/0035-contacts-on-the-object-engine.md). Cutover is off
unless the server sets `platform.migrations.cutover_enabled`; rollback is
always available.

A plugin administrator moves a workspace's people and organisations to the
engine objects `platform.contacts:person` and `platform.contacts:organisation`
one step at a time. Contacts keeps serving the workspace from its own store
throughout. Both routes need `platform.plugins.manage`, reading included.

`GET .../contacts/migration` answers the workspace's `phase` (`legacy`,
`copying`, `copied`, `frozen` or `engine`) with its checkpoint and checksums.

`POST .../contacts/migration` with `{"action": "..."}` runs one step as the
caller and answers its report in `data`:

| Action | What it does |
| --- | --- |
| `dry_run` | Reads everything and writes nothing: records by state, those without an owner, long names, the field plan, every value the engine refuses, and the `blockers` that stop a start |
| `start` | The first copy, after a dry run with nothing blocking; resumes an interrupted copy |
| `catch_up` | Brings a copied workspace level with Contacts, pass after pass, until a pass changes fewer than 100 records |
| `verify` | Compares both sides: counts by state, digests, every record's checksum and history, and each custom field's definition |
| `status` | The same as `GET` |
| `rollback` | Before cutover, gives up the copy: the engine's copied records are removed and the phase returns to `legacy`; it can be repeated. It also releases a workspace a stopped cutover left `frozen` before its verification passed. After cutover, within 30 days, it hands the workspace back to Contacts; see [Rollback after cutover](#rollback-after-cutover). `{"action": "rollback", "accept_losses": true}` accepts the losses a refusal listed |
| `cutover` | Hands a copied workspace to the engine; see [Cutover](#cutover) |

A step runs within the request, so a large workspace is better moved with the
`api contacts-migration` command ([database migrations](../operations/migrations.md#moving-contacts-to-the-object-engine)),
which runs the same steps without a request's time limit.

| Status and code | Meaning |
| --- | --- |
| `400 validation.failed` | No known `action` |
| `409 contacts.migration_phase` | The phase (in `phase`) does not allow the step |
| `409 contacts.migration_blocked` | The dry run found something to fix; `report` holds it |
| `409 contacts.migration_refused` | The engine refused a record or field the step wrote; `errors` names it. Fix it through this API and run the step again |
| `409 contacts.migration_cutover_unavailable` | This server does not turn cutover on |
| `409 contacts.migration_plugin_disabled` | Contacts is not enabled for the workspace; enable it before `cutover` |
| `409 contacts.migration_rollback_closed` | The workspace was cut over more than 30 days ago (`rollback_deadline` has passed) |
| `409 contacts.migration_rollback_lossy` | A rollback after cutover would lose values; `losses` lists them. Run it again with `accept_losses` to go on |
| `409 contacts.migration_verification_failed` | The verification under the freeze found differences; `report` holds them, and writes resumed |
| `500 contacts.migration_state` | The state row holds a checkpoint this tool did not write |
| `503 contacts.migration_activity_behind` | The activity timeline was still recording changes made before the freeze; `pending` says how many. Writes resumed; run `cutover` again |
| `503 contacts.migration_unsettled` | The final pass under the freeze still found changes; `report` holds it. Writes resumed; run `cutover` again |
| `503 contacts.migration_unavailable` | A store failed; running the step again is safe |

### Cutover

`cutover` takes a `copied` workspace, or one a stopped cutover left
`frozen`, in a workspace with Contacts enabled, and runs these steps in
order:

1. **Freeze.** The phase becomes `frozen` in a commit of its own, so
   Contacts writes answer `503 contacts.migrating` while reads go on.
2. **Wait for the activity timeline.** It waits up to 30 seconds for the
   timeline to record every change made before the freeze in the last 24
   hours, since the copy carries the timeline as history. Workspaces on
   SQLite have no timeline worker and do not wait.
3. **Final pass and verification.** Catch-up passes run until one changes
   nothing, then the verification runs.
4. **Grant access.** Each role is given the object permissions its Contacts
   permissions map to (ADR 0035 §4):
   - `contacts.people.read` and `contacts.organisations.read` become read.
   - `contacts.people.write` and `contacts.organisations.write` become
     read, create, edit, delete, view all and modify all.
   - `contacts.settings.manage` becomes `customise` with read on both
     objects.

   Grants only ever add to what a role already holds, and a later
   rollback does not take them back. The `custom:` fields
   already carry `contacts.people.custom-fields.read` or
   `contacts.organisations.custom-fields.read` as their read permission
   from the copy, so only members with that permission see their values.
5. **Bring the objects into service.** The cutover time is saved first.
   From then on, Contacts' v1 events for people and organisations are
   announced from the engine's changes, so a change made between this
   step and the next is not lost. As the objects come into service, the
   entries other plugins named for them join their related-to fields:
   with Activities installed, Person joins tasks' and events' *Who*, and
   Person and Organisation their *Related to*, which brings Log a call and
   the Activity timeline to people and organisations. Each entry joins
   once; one an administrator removes stays removed, through a rollback
   and a later cutover.
6. **Switch to the engine.** The phase becomes `engine`, with
   `cutover_at` and a `rollback_deadline` 30 days later.

If anything fails before the verification passes, the workspace goes back
to `copied` and writes resume. That includes a value the engine refuses,
which you fix through this API before running `cutover` again. Should
going back fail too, the response is that failure rather than the one
before it, and the workspace stays `frozen`: run `cutover` again, or
`rollback` to give the copy up and resume writes. `rollback` works for such
a workspace even while cutover is turned off. After the
verification passes, the workspace stays `frozen` until the cutover
completes; running `cutover` again finishes the remaining steps, all of
which can be repeated. The report lists the final pass, the verification,
the grants, the objects brought into service, the waiting allowlist
entries that joined related-to fields as they did, Activities' among them (`joined`, each with the `object`, `field` and
`target` API names), `cutover_at` and `rollback_deadline`. A resumed
cutover whose objects were already in service lists neither. A workspace already in `engine` answers `409
contacts.migration_phase`.

### Rollback after cutover

Until the workspace's `rollback_deadline`, 30 days after cutover, `rollback`
hands an `engine` workspace back to Contacts' own store:

1. **Work out the losses.** Values Contacts cannot hold, or cannot hide as
   the engine does, are listed: those in an engine custom field whose type
   has no Contacts counterpart or which was deleted on the engine
   (`no_definition`); those in a field that replaced a Contacts definition
   of the same name after cutover (`replaced`); and those in a field with a
   read permission other than the one every Contacts custom field shares
   (`restricted`), since Contacts would show them to everyone who reads
   custom fields. Each loss names the object, the field and how many
   records hold a value in it, whether or not they changed since cutover. With any, the rollback
   answers `409 contacts.migration_rollback_lossy` and changes nothing,
   unless the request sets `accept_losses`.
2. **Freeze.** Writes answer `503 contacts.migrating` and the engine objects
   go back to sleep, so neither side changes. The losses are worked out
   again, since the engine served writes until then; should there be new
   ones not accepted, the rollback stops before writing anything and answers
   the same `409`. The workspace stays `frozen`: run `rollback` again with
   `accept_losses`, or `cutover` to return it to the engine.
3. **Copy back.** By internal id, and without events: the custom field
   definitions as the engine holds them, with those whose field the engine
   deleted removed (the engine keeps a deleted field's name, so a later
   migration could not copy it again); every record the engine changed
   since cutover, organisations first, with its version and stamps; every
   other record still holding a lost value, without it, so none stays
   readable in Contacts' store; the
   deletion for good of Contacts records the engine purged (they are not
   put in the recycle bin, where they could be restored); and the public-id
   counters past every id the engine issued, purged records' included, so
   none is issued twice.
4. The phase returns to `legacy`, writes resume on Contacts' store, and a
   `contacts.migration.rolled_back` audit entry records who rolled back,
   whether losses were accepted, which, and what was written.

The report (`"kind": "reversed"`) counts the organisations, people and
definitions written back or removed and the records purged, with the losses accepted
and the objects put to sleep. Once copying back has started, `cutover`
answers `409 contacts.migration_phase` and `rollback` finishes it, whatever
the deadline; a rollback that stopped before then is not resumed after the
deadline, and `cutover` returns the workspace to the engine. Every write
holds the migration state locked and checks it is the rollback's own, so a
second rollback or a cutover cannot interleave with one. While the rollback
runs, reads answer from Contacts' store as it stood at cutover and as far
as the copy has come. Engine records, their history, owners and shares stay
with the sleeping objects, so moving the workspace again later copies only
what differs.

### After cutover

For a workspace in the `engine` phase, the v1 Contacts routes and the
OData endpoint are deprecated, and every successful response says so: `Deprecation:
@<cutover time>` (RFC 9745, the moment the workspace was cut over) and
`Sunset: <date>` (RFC 8594, six months later, the earliest the v1 API may
be removed for that workspace). Clients should move to the objects API
(`/objects/platform.contacts:person/...`) before the sunset. Workspaces
still served by Contacts' own store get neither header.

The workspace's navigation (`GET .../ui/contributions`) then opens People
and Organisations on the generic object pages: the `contacts` and
`contacts-organisations` entries keep their ids and labels and route to
`/o/platform.contacts:person` and `/o/platform.contacts:organisation`. A
workspace that published customisations of the Contacts pages, or saved a
field layout for `platform.contacts.person` or
`platform.contacts.organisation`, keeps the Contacts pages until engine
record layouts exist. The web shell sends links to the Contacts pages on to
the same record on the generic pages.

Once a workspace is in the `engine` phase, the v1 reads keep their shapes
and codes but are served by the engine as the caller: object permissions,
sharing and field permissions apply as on any engine read. Two things
differ from before cutover: a person's `full_name` is composed from the
first and last name, with white space collapsed, and list cursors issued
before cutover answer `400 contacts.cursor_invalid`, so a client starts
the list again.

Writes keep v1's request shapes and checks, and are then made through the
engine as the caller, so object permissions, sharing, field permissions,
validation rules and automations apply. What the engine refuses comes back
under the v1 field names, such as `telephone` or `custom_fields.foo__c`,
and a duplicate unique value as `custom_field.not_unique`. A `PUT` still
replaces the whole record, and archived records still refuse edits with
`409 contacts.version_conflict`.

The activity timeline (`GET .../people/{id}/activity` and
`.../organisations/{id}/activity`) comes from the engine's record activity
(ADR 0017, "Record activity"): one entry per write, newest first, at most
50, with the write's id, its action (`created`, `updated`, `archived`,
`unarchived`, `deleted` or `undeleted`), the version it left the record
at, who made it and when. Entries copied from Contacts keep their event
ids and versions. It answers `404` for a record the caller cannot see or
one in the recycle bin, as before.

Custom fields are the engine's `custom:` fields on the two objects, and the
definition routes `GET .../custom-fields/{target}` and
`GET .../custom-fields/definitions/{id}` read them as v1 definitions: a
definition's id is its field's, and its `version` the field's. On the
engine, the engine's rules alone decide who may use the definition routes
(ADR 0039, §11):
customising the object (`objects.manage`, or a role's `customise` grant
on it) together with reading the object's records; customising alone is
not enough. `contacts.settings.manage` is not asked there. The routes return definitions only, never record
values, and a definition whose field's read permission the caller lacks
is not listed.
Listing an object's definitions without customising it answers `403`; a
definition on an object the caller does not customise answers `404` when
they customise the other object, and `403` when they customise neither. A field an administrator added on the engine
reads as the nearest v1 type (long text as `textarea`, picklists as
`select` and `multi_select`); fields of types v1 has no counterpart for,
such as lookups, are not listed. A field made read-only reads as
disabled, or archived when it was archived in v1. Record reads and writes
use the same fields, so a custom field whose read permission the caller
lacks is not read or written through v1.

The definition writes (`POST /custom-fields`, `PUT
/custom-fields/definitions/{id}`, `/disable` and `/archive`) change the
engine field and the validation rules guarding it in one transaction,
with the same checks:

- A new definition becomes a `custom:` field with no read permission, as
  any field a customiser adds; administrators restrict it with a field
  read permission or, once data classification is enforced (ADR 0038),
  its classification. Text without a declared `max_length` is engine text,
  at most 255 characters; a declared limit above that makes it long text.
  Numbers keep up to eight decimal places.
- An update cannot change `unique_per_tenant`
  (`422 custom_field.unique_unchangeable`), nor raise a text field's
  `max_length` above 255 (`422 custom_field.max_length_invalid`); other
  limits become or leave the field's rules. Only text, email, telephone and
  number fields can be unique on the engine; others are refused when
  created unique (`422 objects.unique_not_allowed`).
- Disabling makes the field read-only, keeping its values, and removes its
  rules; archiving does the same and records when, and an archived
  definition answers `409` to any further change, as in v1.
- A name already taken, by an active or retired field, answers
  `422 custom_field.api_name_conflict`.
- The definition events (`custom-field-definition-*`) keep their types
  and payloads. The worker consumer `platform.contacts.engine-events-v1`
  publishes them from the engine's `field-created` and `field-updated`
  events on the workspace's `custom:` fields of people and organisations,
  so a change made in the Object Manager is announced too. Each carries
  the engine event as its causation, with the same actor and correlation,
  and arrives shortly after the change rather than in its transaction.
  Only changes made after the workspace's cutover are announced, and a
  field deleted before the worker reaches its event is not.

