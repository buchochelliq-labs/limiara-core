# Objects API

**Status:** experimental authenticated workspace API

The kernel object engine (ADR 0015) lets workspace administrators define
objects and fields at runtime and lets members work with their records. Every
route sits beneath `/api/v1/workspaces/{workspace_id}/objects`, requires an
active membership, and returns `404` when the workspace, object or record must
be concealed.

## Naming

API names are `namespace:name`. Everything a workspace administrator defines
lives in the `custom` namespace (`custom:project`, `custom:status`); plugin
objects and fields use the plugin id (`example.loyalty:tier`). Requests take
the short `name` and the engine qualifies it. Names are a lowercase letter
followed by lowercase letters, digits or single underscores, at most 63
characters. Dots are reserved for relationship traversal in the query
language.

Every object has a three-character key prefix that starts every record id.
Workspace objects always get a digit-first prefix (`000`, `001`, ...); plugin
prefixes start with a letter, so the two never collide. Each definition also
carries an explicit `origin` (`system`, `plugin` or `workspace`).

In the query language and in formulas a dotted plugin namespace directly
followed by `:` is one name, so `example.tracker:milestone.name` traverses
the plugin lookup `example.tracker:milestone`.

## Authorisation

| Operations | Required access |
| --- | --- |
| Create, change and delete objects; read and set object permissions; set field permissions; change a plugin field's allowlist; change the record draft expiry | `objects.manage` |
| Add, change and retire an object's workspace fields, validation rules, quick actions and automations | object `customise`, or `objects.manage` |
| Read the record draft settings | any member |
| See an object and read its records | object `read` |
| Create records | object `create` |
| Change, archive and unarchive records | object `edit`, and edit access to the record |
| Delete and undelete records | object `delete` |
| Read or change every record whatever sharing says | object `view_all` / `modify_all`, or the system permissions `records.view_all` / `records.modify_all` |

Object permissions are granted per role. A stronger grant implies the weaker
ones: `modify_all` implies `view_all` and `delete`, `delete` implies `edit`,
and every grant implies `read`. `customise` (ADR 0035 G10) stands apart:
it grants nothing on records, no record grant implies it, and
`objects.manage` implies it on every object. It covers the object's
workspace fields (not field permissions, which decide who reads what, and
not a plugin field's allowlist), its validation rules, quick actions and
automations, and nothing on any other object: an automation that creates
records on another object or updates the records a lookup points at needs
`objects.manage`. Because automations write fields as the system, a role
that customises an object can still set every field of its own records
through one: grant it as the administrative right it is. It does not
depend on reading a detail object's masters, which governs records only. A
member who customises no object is refused with `403` before any object is
looked up. An object the caller cannot read is reported as `404`, exactly
like a missing one; an operation the caller may not perform on an object they
can read returns `403 auth.permission_denied`.

## Objects and fields

| Method and path | Purpose |
| --- | --- |
| `GET /objects` | Objects the caller can read, with their effective `access`, plus `can_manage` |
| `POST /objects` | Create an object: `name`, `label`, `plural_label`, optional `description`, `name_label`, `sharing_model` (`private`, `read`, `read_write`), `grant_hierarchy`, `searchable`, `in_navigation`, `notes_enabled` |
| `GET /objects/{api_name}` | Describe an object with its active fields in order |
| `PATCH /objects/{api_name}` | Change labels and settings, including `notes_enabled`, `path_field`, `name_from`, `name_auto`, `calendar_start` and `calendar_end`; send `expected_version` |
| `DELETE /objects/{api_name}?expected_version=` | Delete an object; refused with `409 objects.object_referenced` while lookups, or related-to fields that allow nothing else, point to it, and `409 objects.object_in_use` while an automation creates its records |
| `POST /objects/{api_name}/fields` | Create a field |
| `PATCH /objects/{api_name}/fields/{field}` | Change a field; send `expected_version` |
| `DELETE /objects/{api_name}/fields/{field}?expected_version=` | Retire a field; its values disappear from records |
| `GET /objects/{api_name}/permissions` | Every workspace role with its access to the object |
| `PUT /objects/{api_name}/permissions/{role_id}` | Set a role's access: `read`, `create`, `edit`, `delete`, `view_all`, `modify_all`, `customise` |
| `GET /field-permissions` | The permissions a field may name, with their descriptions, for the Object Manager's pickers; needs `objects.manage` |

Field types are `text`, `long_text`, `email`, `phone`, `url`, `number`,
`currency`, `percent`, `boolean`, `date`, `date_time`, `picklist`,
`multi_picklist`, `lookup`, `formula`, `master_detail`, `rollup`,
`related_to`, `text_list` and `address`. A field may be `required`, `unique` (text,
email, phone, URL and number types; case-insensitive), `indexed` (for filters
and sorting) and `searchable` (text types and addresses). Text fields take a `max_length` from 1 to
255 (255 by default), long text from 1 to 131,072, and email fields from 1
to 320, for the longest addresses mail allows (255 by default; ADR 0035 G8);
it can be raised later. An email's local part has at most 64 characters and
its domain at most 255. Picklists take `options` with `value`, `label`,
`active`, `default`, `outcome` and `weight` (see Paths below). Lookups take `reference_object` and a
`delete_behaviour` of `clear` (the default) or `restrict`, and a lookup to
its own object may take `"hierarchy": true` ([Hierarchy
lookups](#hierarchy-lookups)); anything else answers
`objects.hierarchy_not_allowed`. A field's type, uniqueness, lookup target
and `hierarchy` cannot change once it exists. Any field may take
`shown_for` ([Fields shown for some values](#fields-shown-for-some-values)).

A `phone` field holds a number its country's numbering plan has, checked
with libphonenumber's data, which is built in, so a device checks numbers
offline too. It is kept in international format: `912345678`,
`00351 912 345 678` and `+351912345678` are all kept as
`+351 912 345 678`. A number typed without its `+` country code (or `00`)
is read in the workspace's country, which is the country of its time zone
([workspace settings](#workspace-settings)): a workspace in
`Europe/Lisbon` reads it as Portuguese, as does an older name of a zone,
such as `Europe/Kiev` for Ukraine. Field default values and quick action
presets are read the same way. Any country's number is accepted
with its code. A number its country does not have, such as eight digits
in Portugal, or text over 40 characters, answers `records.phone_invalid`;
one without a code in a
workspace whose time zone is of no single country, such as `UTC`, answers
`records.phone_country_code_needed`. Equality filters on a phone field
read the filter value the same way, so `912345678` finds
`+351 912 345 678`, and also match the text as typed, so a number kept as
written is found by that text. A record brought in by an import keeps a number the
check refuses, as written, when it holds at least three digits and only
digits, spaces and `+ ( ) - .`; numbers kept before the check are
unchanged until edited.

A `text_list` field (ADR 0035 G7) holds free-form tags: a JSON array of up
to 50 distinct values of up to 80 printable characters. Each value is
trimmed, blanks are dropped, and values that differ only in case keep the
spelling first given; an empty array clears the field. A value that is too
long or holds a control character answers `records.text_list_value`, more
than 50 distinct values `records.text_list_too_long`, and anything but an
array of text `records.value_type`. A text list is always indexed, per
value and without case, so queries filter it with `INCLUDES` and
`EXCLUDES` (`custom:tags INCLUDES ('vip')` finds `VIP`), and formulas read
it with `INCLUDES` and `ISBLANK`, also without case. It takes no options or
`max_length` and is never unique. The Object Manager types it as one line
of comma-separated values.

An `address` field (ADR 0041) holds a postal address as one JSON object
whose keys are its parts: `line1` and `line2` (up to 200 characters each),
`locality` and `region` (up to 100), `postcode` (up to 20), `country` (an
ISO 3166-1 alpha-2 code such as `FR`, or `XK`) and optional `latitude`
(-90 to 90) and `longitude` (-180 to 180), which come together or not at
all. Only parts with a value are stored: each is trimmed and put in
Unicode normalisation form C, an empty part is dropped, the country is
kept in capitals, and an object with no part clears the field. A part
that is too long, or holds a control character, a format character
(bidirectional embeddings, overrides and isolates, U+061C, zero-width
characters, U+FEFF), a private-use or unassigned code point, or a line or
paragraph separator answers `records.address_part_invalid`, an unknown key
`records.address_part_unknown`, a country that is not a code
`records.address_country_invalid`, coordinates out of range or without
their pair `records.address_coordinates_invalid`, and anything but an
object of text parts `records.value_type`. The parts are the same for
every country; clients order and label them by country, and the door's
parts are written by country everywhere (below).

The door has three more optional text parts (ADR 0053), each kept as it is
written and checked like the others: `building` (a house or building name,
up to 100 characters), `unit` (a flat or other unit, up to 50) and `floor`
(up to 20). `line2` stays free text, and the house number stays in `line1`.
A property reference comes as `reference_type` and `reference`, together or
not at all. The only type is `uprn` (the United Kingdom's Unique Property
Reference Number: 1 to 12 ASCII digits, for an address whose `country` is
`GB` or absent). The type is exact and not trimmed. An unknown type, a
value that breaks its type's rule, one without the other, a reference
beside no text part, or a `uprn` beside another country answers
`records.address_reference_invalid`. The reference is read and hidden with
the address, and is never searched.

A write replaces the whole address. So a client that changes any text part
or the country leaves the reference out, and a client sends back every key
it read. Known limit: a client older than these parts rebuilds the value
from the keys it knows, so saving an address from it drops `building`,
`unit`, `floor` and the reference. The web form now carries text keys it
does not know through a save: up to 20 of them, of at most 1,000
characters each, and it leaves them out when the engine refuses one.

```json
{"custom:site": {"line1": "1 Rue de Rivoli", "locality": "Paris",
  "postcode": "75001", "country": "FR", "latitude": 48.8606, "longitude": 2.3376}}
```

```json
{"custom:site": {"unit": "Flat 2", "building": "Rose Cottage",
  "line1": "12 High Street", "locality": "Ambleside", "postcode": "LA22 0AA",
  "country": "GB", "reference_type": "uprn", "reference": "100023336956"}}
```

An address is always indexed by its `locality`, `region`, `postcode` and
`country`, without case, so queries filter on a part named after the field
with a dot: `custom:site.locality = 'paris'`, `custom:site.postcode IN
('75001', '75002')`, `custom:site.country = 'FR'`, `custom:site.locality
LIKE 'par%'` and `custom:site.postcode = null`; the whole field takes only
`= null` and `!= null`. The street lines, `building`, `unit`, `floor` and
coordinates are not filtered
(`query.address_part_not_filterable`), an unknown part answers
`query.address_part_unknown`, and a part cannot be selected, sorted or
grouped (`query.address_part_unsupported`, `query.sort_invalid`); select
the whole address instead. A searchable address is searched by its text,
never by its coordinates. Formulas read an address as one line of text
(`1 Rue de Rivoli, Paris 75001, FR`), so `CONTAINS`, `BEGINS` and
`ISBLANK` take it. In that line and in search, the door is written where
the country writes it: the unit and floor, then the building, before the
street where the number comes first (`Flat 2, Rose Cottage, 12 High
Street, …` in `AU`, `CA`, `FR`, `GB`, `IE`, `IN`, `NZ`, `PH`, `SG`, `US`
and `ZA`), and elsewhere the building, then the street with the floor and
unit after it (`Rua das Flores 12, 3.º Esq, …`). History keeps old and new values like any field, while
events, the outbox, audit and the change log name the field and never
carry its parts. An address takes no options or `max_length` and is never
unique. A field read permission hides the address and its parts in every
place, filters included.

A `master_detail` field (ADR 0025) is a lookup to the record's master. It
takes `reference_object`, is always required, and has no delete behaviour,
default or uniqueness. Only an object without records can get one, an object
has at most two (two make a junction object), and masters cannot themselves
be details: creating one otherwise fails with `objects.master_detail_invalid`,
`409 objects.master_detail_limit_reached` or
`409 objects.master_detail_has_records`. Turning `required` off fails with
`objects.master_detail_settings_invalid`.

A `rollup` field (ADR 0026) summarises the master's detail records. It takes
`rollup` with `function` (`count`, `sum`, `min` or `max`), `object` (the
detail object), `relationship` (its master-detail field pointing here) and,
for anything but a count, `field` (the detail field to summarise: a number,
currency or percent field, or for a minimum or maximum also a date or
date-time). Creating one fails with:
- `objects.rollup_object_unknown`;
- `objects.rollup_relationship_invalid`;
- `objects.rollup_field_required`, `objects.rollup_field_not_allowed` or
  `objects.rollup_field_invalid`;
- `409 objects.rollup_limit_reached` beyond 25 roll-ups on an object.

The result type is in `formula_type`. The summarised field is indexed if it
was not, and turning its index off fails with `objects.rollup_needs_index`.
Deleting the summarised field, the master-detail field or the detail object
fails with `409 objects.field_in_use` or `objects.object_in_use`.

### Field permissions

A field may name a `read_permission` and a `write_permission` (G5 of
ADR 0035): permission ids from the workspace's catalog, such as
`contacts.people.custom-fields.read`. Administrators with `objects.manage`
set them on workspace fields with `POST .../fields` and
`PATCH .../fields/{field}` (`null` removes one); a plugin declares them on
its own fields in its manifest, and administrators cannot change those
(`409 objects.plugin_owned`). A malformed id fails with
`objects.field_permission_invalid`, and one the catalog does not hold with
`objects.field_permission_unknown`. Formula and roll-up summary fields take
a read permission only. The settings are metadata: changing them moves the
workspace metadata version, and device replicas take them with the rest of
the definition. A field the member may no longer read leaves the replica
with its values, the member's unsent edits to it included
([ADR 0024](../adr/0024-limiara-on-device.md#fields-that-leave-and-return-2026-12-22)
lists what is removed and what is not: an answer typed for the field in
a guided create's draft stays until that draft is restored, discarded or
expired); the unsent changes that went are counted in the `dropped` of
the device's [drafts notices](#drafts-on-a-device). One made readable again
comes back, and the object's records are read again, after the member's
edits are pushed. A role gaining or losing a
field's permission does not move the metadata version.

A member without a field's read permission never sees the field:

- `GET /objects/{api_name}` leaves it out; administrators with
  `objects.manage` see every field, each with the caller's `access`
  (`{"read": …, "edit": …}`);
- records, lists, composite results and device sync never carry its value;
- the query language, list filters and reports treat it as a field the
  object does not have (`query.field_unknown`, `records.field_unknown`):
  it cannot be selected, filtered, sorted or grouped on, also across a
  relationship, so a shared report that names one fails for that member;
- search never matches a field with a read permission, for anyone, and
  results show only fields the caller reads;
- history entries for it are left out, and change log entries do not name
  it (an entry whose changes were all to hidden fields stays, naming none,
  because the record's version moved);
- related lists through it and timeline sources that need it are left out;
- quick actions that preset it, or a create action whose reference field
  it is, are left out of `GET .../quick-actions` (and so of device
  replicas) and of the timeline's actions, as are those that preset a
  field the member reads but may not change: a member is offered only
  actions they can complete. Administrators with `objects.manage` list
  every action to maintain it; the save stays refused for anyone;
- a formula field that reads it, on the record, through a lookup or through
  another formula field, and a roll-up summary of it, are hidden too.
  Formulas and roll-ups are computed with full access and hidden whenever
  they depend on a field the member cannot read, so they never leak one.

Writing needs reading: a write that names a field the caller cannot read
fails with `records.field_unknown`, before its value is looked at. A
member who reads a field but lacks its write permission gets
`403 records.field_not_writable`, with an `errors` entry for each such
field, when a create gives it a value or an update changes it; an update
that sends its current value, and a create that leaves it to its default,
succeed.

The check is one engine function (`FieldSecurity::field`), applied to
every request as the member, on the server and in a device's replica.
System context bypasses it, as it bypasses sharing: the kernel, a plugin's
installation, the migrator (G4, when it lands), automations, validation rules, lookup filters
and roll-up summaries kept current read and write every field. Because they
run that way, a member who customises an object without `objects.manage`
(G10) is held to their own access when writing them: an automation, a
validation rule, a lookup filter or a formula field (which the others
inline) may name only the fields the member reads (`automations.*_invalid`,
`rules.condition_invalid`, `objects.formula_invalid` or the query
language's `query.field_unknown`, as for a field the object does not
have), and an automation may set only fields the member may change.
Otherwise such a member could have an automation copy a hidden value into a
field they read, or test one through a rule's outcome. Administrators set
field permissions themselves, so they are not held to this, nor are a
plugin's installation and the migrator, which are system context. Member permissions never bypass it: `records.view_all` and `records.modify_all` widen record
access, not field access. Role-based field-level security (#316) is a
follow-up that extends the same function.

### Field governance

A field may carry governance declarations (ADR 0035 G9): what it holds,
why, for how long, and whether it is stored encrypted. Send them as
`governance` when creating or changing a field; describing an object
returns them on each field, with `null` and `false` for what was not
declared.

```http
POST /api/v1/workspaces/{workspace}/objects/custom:patient/fields
{"name": "diagnosis", "label": "Diagnosis", "field_type": "text",
 "governance": {"data_classification": "sensitive", "purpose": "Providing care",
                "retention_days": 3650, "encrypted": true}}
```

| Property | Meaning |
| --- | --- |
| `data_classification` | `public`, `internal`, `personal` or `sensitive`. Left out, the field is unclassified. |
| `purpose` | Why the values are processed, at most 4,000 characters, trimmed. |
| `retention_days` | How many days the values are meant to be kept: a positive number. |
| `encrypted` | Whether the values are declared as stored encrypted. `false` by default. |

The rules are those Contacts applies to its custom fields, each answering
`400` with the issue on `governance.<property>`:

- A field classified `internal`, `personal` or `sensitive` states a
  purpose (`objects.purpose_required`).
- A `sensitive` field is declared encrypted
  (`objects.encryption_required`).
- A blank or overlong purpose answers `objects.purpose_invalid`, and a
  retention of zero days or fewer `objects.retention_invalid`. Unknown
  properties and classifications are refused.

A change sends the whole document, which replaces the old one; `{}` clears
it, and a change without `governance` keeps it. A plugin's fields take
their declarations from the manifest, so administrators cannot change
them (`409 objects.plugin_owned`).

These are declarations only. Nothing enforces retention or encryption
yet, they do not hide or protect values (field permissions do that), and
they stay on the server: device replicas do not carry them.

### Read-only fields

A field may be `read_only` (ADR 0035 slice 3): its values are shown but no
member changes them, administrators with `records.modify_all` included,
and no automation may be defined to set one (`400
automations.field_invalid`). Describing an object returns `read_only` on
each field and the field's `access.edit` is `false`; a write that sets or
changes one answers `403 records.field_not_writable`, as a field
permission would, while a write that sends its stored value unchanged
passes. Set it with `"read_only": true` when creating or changing a field,
and make the field editable again with `false`. A field an active
automation sets cannot become read-only (`409 objects.field_in_use`). Device replicas carry it
and refuse the same writes. Only the kernel's migrator sets such values,
which is how Contacts' disabled and archived custom fields, still shown in
Contacts but frozen, keep their values on the engine.

### Plugin settings

A field on an object a plugin declared may keep settings for that plugin:
a JSON object of at most 16 KiB that the engine stores with the field and
never reads. Contacts uses them for what its v1 API says about a custom
field that the engine's field does not, such as a `json` type kept as long
text (ADR 0035 slice 4). They are not part of this API: no request body
sets them and no response or device replica carries them. Only the
declaring plugin's own routes, acting as the member, and the kernel's
migrator write them, in the same change as the field; any other caller
is refused (`403`), as is a field on an object no plugin declared.
Settings that are not an object, or larger than 16 KiB, answer `400
objects.plugin_settings_invalid`. Other changes to the field keep them.

### Paths and outcomes

A picklist option may carry an `outcome` (ADR 0037 §1): `open`, the default,
`positive` or `negative`. A value other than `open` closes the record: the
record page's path groups it last and the board hides it unless asked. Only
a single-value picklist's options may have an outcome; a multi-select
picklist's answer `400 objects.options_invalid`. An option may also carry a
`weight`, a percentage from 0 to 100, such as a deal stage's probability;
other values answer `400 objects.options_invalid`.

An object's `path_field` (ADR 0037 §2) is the API name of one of its
active single-value picklists, or `null`. The record page shows its options
as a path, and the board view groups records by it. `PATCH /objects/...`
sets it; a field that is not one of the object's single-value picklists
answers `400 objects.path_field_invalid`, and `null` clears it. A field is
not deleted while it is the path (`409 objects.field_in_use`). A member who
cannot read the field (field permissions) is described an object with no
`path_field`. Describing an object always returns `path_field`; device
replicas carry it with the rest of the definition.

An object's `calendar_start` and `calendar_end` (ADR 0041 §4) name the
fields its records start and end on, for the calendar view and Reschedule.
`PATCH /objects/...` sets them: `calendar_start` is one of the object's
active date or date-time fields, and `calendar_end`, when there is one,
another of its active fields of the start's type. Anything else, or an end
without a start, answers `400 objects.calendar_field_invalid` with the
setting as the issue's `field`. Leaving either out keeps it, `null` clears
it, and clearing the start clears the end. A field is not deleted while it
is named (`409 objects.field_in_use`). A member who cannot read the end is
described an object without it. A plugin's objects take theirs from the
plugin's manifest.

### Notes

Every record has a standard Notes field, `notes` (ADR 0051 §4): long text
kept on the record itself, like `name`, with the record's own access.
Whoever can read the record reads its notes, and whoever can edit it
changes them through the ordinary create or update, with the record's
`expected_version`. Notes are checked as a long-text field is: trimmed,
blank meaning none, line breaks and tabs kept, other control characters
refused (`records.value_invalid`), and at most 32 768 characters
(`records.value_too_long`). A change to notes is named in the change log,
events and audit (`changed_fields`), kept in history when the object tracks
it, and its words are found by search. The query language selects `notes`
but never filters, sorts or groups on it (`query.field_not_indexed`), and
formulas cannot read it.

Notes are on for every object, platform, plugin and workspace alike.
`notes_enabled` on the object turns them off: `POST /objects` takes it,
`PATCH /objects/...` changes it, also on a plugin's objects, and describing
an object returns it. The change is audited as any object change. While
notes are off, records are returned without `notes`, a write that sends it
is refused as an unknown field (`records.field_unknown`), the query
language does not know it (`query.field_unknown`), search does not find
its words, history leaves its entries out, and devices are sent none and
let go of the notes they held. What records hold is kept, and comes back
when notes are turned on again.

### Composed names

An object's `name_from` (ADR 0035 G17) makes the engine write every
record's name from two or three of the object's own active text fields:

```json
{"expected_version": 4, "name_from": {"fields": ["custom:first_name", "custom:last_name"], "separator": " "}}
```

- The name is their non-empty values, trimmed, in order, joined by
  `separator` (a space by default; at most five printable characters) and
  cut to 255 characters. Anything else answers
  `400 objects.name_from_invalid`; `null` clears it.
- Writes compose the name on create and whenever one of the fields
  changes. A body that sends `name` answers `400 objects.name_composed`,
  and a record whose fields would all be empty answers
  `400 records.name_required` on the first of them. The name stays a
  stored column, so lists, sorting, queries and search are unchanged.
- Setting or changing it renames every record, in the recycle bin too, in
  the same request: each rename is a system change with its own version,
  history entry, change-log entry and `record-updated` event. A record
  whose fields are all empty keeps its name. Clearing it keeps every name
  as it is and lets members write names again.
- Every member who reads a record reads its name, in lists, search and
  lookups, so the fields may not have a `read_permission` (field
  permissions): naming one, or giving one a read permission while it
  makes the name, answers `400 objects.name_from_invalid`.
- A field is not deleted while it makes the name
  (`409 objects.field_in_use`). Describing an object returns `name_from`,
  and device replicas compose names offline the same way.

### Auto-numbered names

An object's `name_auto` (ADR 0045 E4) makes the engine name every new
record with a prefix and the object's next number:

```json
{"expected_version": 4, "name_auto": {"prefix": "PC-", "digits": 6}}
```

- The name is `prefix` and the number padded with zeros to `digits`:
  `PC-000001`, `PC-000002`. A number with more digits is written in full.
  `prefix` has at most 10 printable characters, without `~` or leading
  spaces, and may be empty; `digits` is 1 to 10. Anything else, or an
  object that also has `name_from`, answers
  `400 objects.name_auto_invalid`; `null` clears it.
- A body that sends `name`, on create or update, answers
  `400 objects.name_numbered`. Automations cannot set the name either
  (`400 automations.field_invalid`).
- Numbers count per object and workspace, apart from record ids, and are
  given in the order records are created. A create that fails leaves no
  gap; a deleted record's number is not given again.
- Setting it leaves existing records' names as they are. Clearing it
  keeps every name and lets members write names again; setting it again
  carries on from the last number given.
- Imported records (`import_records`) keep the names they come with, and
  the next number follows the highest one an imported name carries.
- A device replica gives a record made offline a provisional name with
  `~` before its own count (`PC-~000001`) and does not push it. The
  server numbers the record when it syncs, and the device takes the
  server's name with the answer. Describing an object returns
  `name_auto`.

### Plugin objects

Plugins declare objects and fields in their manifest (`[[objects]]`, see
[Declaring objects](../plugins/objects.md)); enabling the plugin in a
workspace creates or migrates them, and only installation creates names in
a plugin's namespace: `POST /objects` and `POST .../fields` always create
`custom` names. Describing a plugin object returns `"origin": "plugin"` and
`"owner_plugin": "<plugin id>"`, and each of its fields its own `origin`:
`plugin` for the plugin's, `workspace` for the `custom` fields
administrators add.

- `PATCH .../fields/{field}` and `DELETE .../fields/{field}` on a plugin's
  field, and `DELETE /objects/{api_name}` on a plugin object, answer
  `409 objects.plugin_owned`, with one exception: a `PATCH` of a plugin's
  related-to field that sends only `expected_version` and
  `reference_objects` changes its allowlist (see Related-to fields).
- `PATCH /objects/{api_name}` on a plugin object may change only
  `sharing_model`, `grant_hierarchy` and `notes_enabled`; any other setting, `path_field`,
  `name_from`, `name_auto`, `calendar_start` and `calendar_end` included,
  answers `409 objects.plugin_owned`.
- Custom fields, validation rules, automations, quick actions and object
  permissions on plugin objects work as on any object. Role permissions
  start empty, as for a new workspace object.

While the plugin is disabled or removed in the workspace, its objects are
suspended: every route answers `404` for them as for a missing object,
`GET /objects`, search, queries, related lists, navigation and device sync
leave them out, and nothing about them changes. Lookup and related-to
values on other objects that point at their records are kept and saved
again unchanged, but are not named in `related`, and new values to them
are refused like values to a missing record. Enabling the plugin again
brings them back as they were.

### Related-to fields

A `related_to` field (ADR 0033 §1) points to a record of any object in an
allowlist set on the field, such as an activity about an account, a deal or
a case. It takes `reference_objects`, 1 to 10 distinct API names of active
objects, kept in the order given; `reference_object` stays `null`. Its
delete behaviour is always `clear`; it has no default, is never unique and
takes no lookup filter yet.

```json
{"name": "regarding", "label": "Regarding", "field_type": "related_to",
 "reference_objects": ["custom:account", "custom:deal"]}
```

Describing the object returns the field with
`"reference_objects": ["custom:account", "custom:deal"]`,
`"reference_object": null` and `"delete_behaviour": "clear"`; other field
types return `"reference_objects": null`. Creating one fails with:
- `objects.reference_objects_invalid` when the list is missing, empty, longer
  than 10 or names an object twice, or when another type sends one;
- `objects.reference_object_unknown` when it names an unknown or deleted
  object;
- `objects.reference_object_invalid` when it also sends `reference_object`;
- `objects.delete_behaviour_not_allowed` for `restrict`;
- `objects.lookup_filter_not_supported` for a `lookup_filter`, also on
  `PATCH`;
- `objects.unique_not_allowed` and `objects.default_not_allowed`.

A plugin's related-to field (`"origin": "plugin"`) may have an empty
allowlist: plugins may ship one empty or partial, and its list takes 0 to
10 objects instead of 1 to 10. While it is empty, every value is refused
with `records.reference_object_not_allowed`, and so is every `object` on
the candidates route. Upgrading the plugin never changes it.

`PATCH .../fields/{field}` takes a new `reference_objects`, which replaces
the allowlist and is checked the same way; on a plugin's field it may be
the request's only change. An object entering the allowlist of a plugin's
field gains the create quick actions the plugin declares for it
([related actions](../plugins/objects.md#related-actions)); one that cannot
be added, because the object already has an action of that name or 10
actions, is skipped and audited as `objects.quick_action.skipped`, and the
`PATCH` still succeeds. Taking an object out clears
nothing: values that point to its records stay and are still named in
`related`, but new values to it are refused, its records lose the field's
related list, and create quick actions on it that fill the field are
deleted. Deleting an allowed object takes it out of every allowlist, as a
field change with its own event, and clears the values that point to its
records outside the recycle bin, each as a record update. An object that
is the only one a related-to field of another object allows cannot be
deleted (`409 objects.object_referenced`), as for a lookup's target.

Formulas, validation rules and automation formulas cannot use a related-to
field (`objects.formula_invalid`, `rules.condition_invalid`), and it cannot
be a roll-up's relationship (`objects.rollup_relationship_invalid`).

## Records

| Method and path | Purpose |
| --- | --- |
| `GET /objects/{api_name}/records` | List records |
| `POST /objects/{api_name}/records` | Create a record from `name` and field values |
| `GET /objects/{api_name}/records/{id}` | Read a record; `include_deleted=true` reads it from the recycle bin |
| `PATCH /objects/{api_name}/records/{id}` | Change only the values sent; `null` clears; send `expected_version` |
| `DELETE /objects/{api_name}/records/{id}?expected_version=` | Move a record to the recycle bin |
| `POST /objects/{api_name}/records/{id}/undelete?expected_version=` | Restore a record from the recycle bin |
| `POST /objects/{api_name}/records/{id}/archive?expected_version=` | Archive a record |
| `POST /objects/{api_name}/records/{id}/unarchive?expected_version=` | Bring an archived record back |

A record carries the standard fields of ADR 0014 (`id`, `object`, `name`,
`owner`, `created_at`, `created_by`, `updated_at`, `updated_by`,
`touched_at`, `version`, `archived_at`, `is_deleted`, `deleted_at`,
`deleted_by`), then
`notes` when the record has notes and its object has them on (see Notes),
followed by its values keyed by field API name, then `related`, which maps the id of
each lookup, master-detail or related-to target the caller can read to that
record's name, and `related_objects`, which maps the same ids to the
target's object API name, so a client can link to a related-to target.
Targets the caller cannot read are left out of both, so a lookup shows only
its id.

```json
{"id": "0a2000000000001AB", "object": "custom:task", "name": "Call Acme",
 "custom:regarding": "0a0000000000003CD",
 "related": {"0a0000000000003CD": "Acme"},
 "related_objects": {"0a0000000000003CD": "custom:account"}}
```
`owner`, `created_by`, `updated_by` and `deleted_by` are references to the
member's user record with their display name. `deleted_by` is set while the
record is in the recycle bin, and is `null` when the system deleted it or
when nothing says who did.

A create may send `id` to keep an id a device assigned offline (ADR 0031):
it must carry the object's key prefix and come from the device range, or
the create is `400 records.id_invalid`. Creating again with the same id
returns the record the caller already created; anyone else's id is
`409 records.id_taken`. Composite creates and bulk inserts take `id` the
same way, so offline records that refer to each other push with their
references intact.

Lists accept `status`: `active` (the default: live records that are not
archived), `archived` (live, archived records), `all` (every live record),
`deleted` (the recycle bin, archived or not), or `any` for sync clients, where
deleted records are tombstones and archived ones carry `archived_at`; `sort` (`name`, `created_at`, `updated_at`,
`touched_at`), `touched_after` (an RFC 3339 time; only records touched
strictly after it), `direction` (`asc`, `desc`), `limit` (1 to 200), `cursor`,
`search` (text the record name contains, at most 100 characters), `owner=me` and up to ten
`filter[{field_api_name}]={value}` equality filters on indexed fields. Pages
use keyset cursors that are only valid for the sort and direction that issued
them.

Records of an object with a master-detail field follow their master, through
the first master-detail field created: members see a detail when they can
see its master, and create, edit and delete details when they can edit the
master. The object's own default access, and manual shares, do not apply to
details, and the object is only accessible to roles that can read every
master object. A new detail needs a master the member can edit
(`records.master_read_only`), and a detail cannot move to another master
(`records.master_locked`). Deleting a master moves its details to the
recycle bin with it, and restoring the master restores them; a detail whose
master is in the recycle bin cannot be restored on its own
(`409 records.master_deleted`). A record created while a master-detail field is
being added to its object fails with `409 records.definition_changed`;
retrying it applies the new field.

Roll-up values are stored on the master and are read-only
(`records.field_read_only`). Saving, deleting or restoring a detail updates
its masters' roll-ups in the same request, as a new version of each master
whose summary changed.

Lookup values are record ids. Setting a lookup needs read access to the target
object; an unreadable target is reported like a missing one
(`records.reference_not_found`). Deleting a target clears referencing lookups
or, for `restrict` lookups, fails with `409 records.delete_restricted`;
undeleting it puts the cleared values back where they were not changed since
(see [Recycle bin](#recycle-bin)). A
record in the recycle bin releases its unique values; undeleting it fails with
`409 records.duplicate_value` if another record took one meanwhile.

### Hierarchy lookups

A lookup to its own object with `"hierarchy": true` (ADR 0045 E3), such as
a parent account or the building a flat is in, forms a tree. A write that
sets it is refused, on the field, with `records.hierarchy_cycle` when the
target is the record itself or a record below it, and with
`records.hierarchy_too_deep` when the record, or anything below it, would
be more than ten levels down, the top record being the first. Records in
the recycle bin count, and the chain is checked whole whoever can read it,
so the refusal says only that the value would make a cycle or go too deep.
The rule binds automations and the system as well as members. Changes to
one field's values are made one at a time, so two at once cannot make a
cycle between them. Undeleting a record skips a cleared value that would
(`hierarchy`, see [Recycle bin](#recycle-bin)). Describe returns
`"hierarchy": true` on such a field.

### Fields shown for some values

A field may take `"shown_for": {"field": "custom:kind", "values":
["business"]}` (ADR 0045 E5), naming another active picklist of the same
object and some of its values. Forms and record pages show the field only
while the record's value of that picklist is one of them; a record without
a value shows none of the fields shown for some values. The field keeps
its value when the picklist changes, and a required field is required only
while it is shown, for members, automations and imports alike.

It is presentation only, not access control: the API, queries, reports,
exports and the assistant bridge read the field whatever the picklist
holds. A value that must be protected uses a field permission or a
classification.

Each value is named once and must be one of the picklist's (`objects.shown_for_invalid`,
as is a picklist that is itself shown only for some values of this field,
directly or through others). The values are kept in the picklist's order.
Send `"shown_for": null` to `PATCH /objects/{api_name}/fields/{field}` to
show the field always. A picklist named by another field's `shown_for` is
not deleted (`409 objects.field_in_use`). Describe returns `shown_for` on
each field, `null` when it shows always, and device replicas carry it.
Administrators set it on workspace fields; a plugin's field takes it from
the plugin's manifest.

### Workspace values on a plugin's picklist

A plugin's picklist is the plugin's: its values change with the plugin's
manifest. A plugin may declare one `extensible` (ADR 0045 E7), and describe
then returns `"extensible": true` on the field. Administrators with
`objects.manage`, and members whose role may customise the object, may
then send the field's whole list of values to
`PATCH /objects/{api_name}/fields/{field}` with `options` and nothing else:

- The plugin's values come first, in the plugin's order, each with the
  value, label, outcome and weight the plugin gave it. Only `active` may
  change, so the workspace may deactivate a value of the plugin's but not
  relabel, reorder or remove it. A deactivated default is no longer the
  default.
- The workspace's own values follow, in the workspace's order. Each value
  starts with `custom:`, as `custom:waiting`, which a plugin's values never
  do, so a later version of the plugin never declares one of them. They may
  be added, relabelled, reordered, deactivated and removed like a workspace
  picklist's, may carry an outcome and a weight, and are never the default.
- Values are unique ignoring case across both.

Anything else answers `400 objects.options_invalid`; changing anything
else about the field answers `409 objects.plugin_owned`, as for any
plugin field. The engine marks the workspace's values with
`"workspace": true` on each option, whatever the request sends; on a
workspace's own field no value is marked.

An upgrade of the plugin brings its values in line with its manifest and
keeps the workspace's: its own values first, then those it no longer
declares, inactive, then the workspace's values as the workspace left
them. A value of the plugin's that the workspace deactivated stays
inactive, including one the plugin had removed and declares again, until
the workspace turns it back on. A plugin that stops declaring the
picklist `extensible` keeps the workspace's values as they are, and the
workspace can no longer change them.

Related-to values are record ids too, checked like lookups: the target must
exist and be visible to the writer (`records.reference_not_found`), and be a
record of an object the field allows now
(`records.reference_object_not_allowed`, only for a target the writer can
see). A value a change leaves as it was is kept, even if its object was
taken out of the allowlist. Deleting the target always clears the value.
The query language filters a related-to field by `=`, `!=`, `IN` and
`NOT IN` on record ids, and `= null` or `!= null`; following it, as in
`custom:regarding.name`, fails with `query.relationship_unsupported`.

### Checking a typed value

A form can check a value while the member types it, before anything is
saved.

| Method and path | Purpose |
| --- | --- |
| `POST /objects/{api_name}/fields/{field}/check` | The value as a save would store it, or the issue a save would raise; nothing is saved |

The body is `{"value": ...}`, the value as a create or update would send it
for the field, and nothing else (another key is `400 request.invalid`). The
value is read exactly as a save reads it, a phone number in the
workspace's country, and answered as `200` with `value`, the normalised
value (`null` for an empty one, which a save would clear). A valid phone
number also has `phone`, with its `kind` (`mobile`, `landline` for a fixed
line, or `other`: a number its country's plan cannot place as either, as in
the United States, and toll-free, premium-rate, VoIP and other service
numbers) and its `country`, the ISO 3166-1 alpha-2 code of its numbering
plan (`null` for a code of no single country):

```json
{"value": "+351 912 345 678", "phone": {"kind": "mobile", "country": "PT"}}
```

A value the field does not take answers the usual
`400 validation.failed` with the one issue under the field, such as
`records.phone_invalid`, `records.phone_country_code_needed`,
`records.email_invalid` or `records.url_invalid`. A text value longer than
131,072 characters (the longest a long text field holds) is
`records.value_too_long` before it is read.

The check applies a save's permissions: the object must be one the caller
reads (else `404`) and may create or edit records of (else
`403 auth.permission_denied`); a field they cannot read, or that the object
does not have, is `400` with `records.field_unknown`, and one they read but
may not change is `403 records.field_not_writable`. The record name is not
a field and is not checked here. Uniqueness, required fields and
validation rules are checked only when the record is saved. A device
answers the route from its replica, in a standalone workspace too.

### Related lists and lookup filters

Related lists and lookup filters are described in ADR 0028.

| Method and path | Purpose |
| --- | --- |
| `GET /objects/{api_name}/records/{id}/related` | The first 5 records of each related list |
| `GET /objects/{api_name}/records/{id}/related/{object}/{field}?cursor=` | The next 50 records of one related list |
| `GET /objects/{api_name}/fields/{field}/candidates` | The records a lookup may take, with optional `search` and `cursor`; a related-to field needs `object`, one its allowlist names |
| `GET /objects/{api_name}/records/{id}/timeline?cursor=` | The record's Activity timeline (ADR 0033 §4): open records and a page of past ones |

A record has one related list for each lookup or master-detail field that
points at its object, and each related-to field whose allowlist names it,
from an object the caller can read, up to 20 lists. Each list has `object`,
`object_label`, `object_plural_label`, `field`, `field_label`,
`master_detail`, `field_type` (`lookup`, `master_detail` or `related_to`),
`data` (`id` and `name` of records, by name)
and `next_cursor`. The lists are read as the caller, like a query, so each
member sees only the related records they may see. An unknown relationship
is `404`.

A lookup or master-detail field may have a `lookup_filter`. This is one
condition on the target object, as written after `WHERE` in a query, such
as `custom:active = true`, at most 1,000 characters. Setting it checks that
it runs on the target for the caller, with room under the query's
condition limit for the two conditions the engine adds (the record and the
picker's search). Its problems are reported under `lookup_filter`. Ordering, grouping or limits, or a filter on another field
type, fail with `objects.lookup_filter_invalid`. Send `"lookup_filter": null`
on `PATCH .../fields/{field}` to remove it.

When a member sets a filtered lookup to a new value, the target must meet
the filter (`records.lookup_filter_mismatch`). Values a change leaves as they
were are kept. Automation writes are not bound by the filter. A filter that
no longer runs, for example after a field it names was deleted, refuses new
values with `records.lookup_filter_invalid` until it is fixed. A filter may
use `$me`: it is the member making the change when a value is checked, and
the member picking when candidates are listed, so `owner = $me` limits each
member to their own targets. A filter may also name the record being
edited as `$record.id` and look through a relationship object with
`IN (SELECT …)` (see Query, ADR 0045 E1):

```text
id IN (SELECT custom:contact FROM custom:property_contact
       WHERE custom:property = $record.id AND custom:current = true)
```

limits a property's primary contact to its current contacts. On a record
not yet saved `$record.id` matches nothing, so such a value is set once
the record exists. The subquery reads as the member, so it finds only the
relationships they may see; a member who cannot read the relationship
object at all cannot set the field (`records.lookup_filter_invalid`). The
picker names the record being edited with
`record` (`…/candidates?record={id}`), which must be a record of the
object that the caller sees (`404` otherwise); without it, the record is
new. Candidates are
the target records the caller sees that meet the filter, by name, 50 to a
page. `search` matches text the name contains, at most 80 characters. A
related-to field's candidates are those of the object named by `object`;
leaving it out, or naming an object the field does not allow, fails with
`records.reference_object_not_allowed` on `object`.

### Activity timeline

`GET /objects/{api_name}/records/{id}/timeline` lists the records of plugin
objects that declare a timeline (`[objects.timeline]`, see
[Declaring objects](../plugins/objects.md)) and point at the record through
one of their declared fields, merged across sources. It runs as the caller,
like related lists: a record the caller cannot read is `404`, and only
records the caller may see are listed. Sources whose plugin is disabled, or
whose object the caller cannot read, contribute nothing.

```json
{"sources": 2,
 "open": [{"object": "platform.activities:task", "object_label": "Task",
   "id": "tsk00000000001AB", "name": "Send the proposal",
   "date": "2026-11-12", "date_field": "platform.activities:due_date",
   "date_type": "date", "created_at": "2026-11-10T09:12:00.000000Z",
   "open": true, "through": "platform.activities:related_to",
   "details": [{"field": "platform.activities:status", "label": "Status", "value": "Open"},
               {"field": "platform.activities:priority", "label": "Priority", "value": "Normal"},
               {"field": "platform.activities:type", "label": "Type", "value": "To do"}]}],
 "open_more": false,
 "past": [{"object": "platform.activities:event", "object_label": "Event",
   "id": "evt00000000002CD", "name": "Kick-off",
   "date": "2026-11-09T10:00:00.000000Z", "date_field": "platform.activities:starts_at",
   "date_type": "date_time", "created_at": "2026-11-01T08:00:00.000000Z",
   "open": false, "through": "platform.activities:related_to", "details": []}],
 "next_cursor": null,
 "actions": ["log_a_call"]}
```

- `sources` counts the sources that can point at the record and that the
  caller can read. With none the response is empty, not an error, and the
  web record page shows no Activity section.
- `open` holds open records (a declared picklist value, or a date today or
  later for `"upcoming"`), soonest date first, then those without a date,
  oldest first: at most 50, with `open_more` when there are more. It comes
  only with the first page.
- `past` holds every other record, newest first by its date, or by
  `created_at` when it has none; a date counts from midnight UTC. Pages
  hold 20; pass `next_cursor` back as `cursor`. A cursor another timeline
  issued, or an altered one, is `400 timeline.cursor_invalid` on `cursor`.
- Each item carries its object's API name and label, the record's `id` and
  `name`, its `date` with `date_field` and `date_type` (`date` or
  `date_time`), `created_at`, `open`, the `through` field that points at
  the record, and `details`: up to three of the object's picklist values,
  as their labels, in field order. Everything else is read from the record.
- `actions` names the record's create quick actions whose target object is
  a timeline source the caller can read, in quick-action order: the web
  page offers these in the Activity section. Whether the member may run
  one is still decided by the target object's `create` access.

### Archiving

Archiving (ADR 0035 G1) takes a live record out of everyday use without
deleting it, as Salesforce's archived records are kept: it stays readable by
id, keeps its values, lookups, owner and shares, and can still be changed,
deleted and restored. Archive and unarchive are edits: they need the
object's `edit` permission and edit access to the record through ownership,
the role hierarchy, a manual edit share or `modify_all` (ADR 0016), exactly
as an update does, and they take `expected_version`. Each one moves the
record's `version`, `updated_at`, `updated_by` and `touched_at`, sets or
clears `archived_at`, and answers with the record. Neither runs validation
rules or automations, since no value changes.

Archiving is not idempotent. The refusals are, in this order after access:

| Status and code | When |
| --- | --- |
| `404 resource.unavailable` | The record does not exist or the caller cannot see it |
| `403 auth.permission_denied` | The caller can see it but has no edit access |
| `409 records.deleted` | The record is in the recycle bin; restore it first |
| `409 records.already_archived` | Archiving a record that is archived |
| `409 records.not_archived` | Unarchiving a record that is not archived |
| `409 records.version_conflict` | `expected_version` is not the current version |

The record's state is checked before its version, so a client that missed
someone else's archive learns that rather than seeing a version conflict.

Where an archived record shows:

| Surface | Archived records |
| --- | --- |
| `GET .../records/{id}` and record history | shown, with `archived_at` |
| `GET .../records` | left out unless `status=archived` or `status=all` |
| Record queries and saved reports | left out unless the query sends `include_archived=true` (or `include_deleted=true`) |
| Global search | left out |
| Lookup and related-to pickers (`.../candidates`) | left out |
| Related lists and the Activity timeline | left out |
| Existing lookups to an archived record | kept, with its name in `related`; paths through the lookup still read it |
| Setting a lookup to an archived record by id | allowed, subject to the field's lookup filter |
| Sync (`status=any`, revocations) | kept, with `archived_at`, so devices hold it |

A record in the recycle bin keeps its `archived_at`: `status=deleted` lists
it, and undeleting it brings it back archived. On a synced device
archiving and unarchiving are made on the server: the command bridge
answers `403 sync.server_only`, and the replica takes the server's
`archived_at` with each record it pulls.

### Recycle bin

A deleted record stays in the recycle bin for 15 days (ADR 0014 §5, ADR
0035 G2), archived or not, and can be undeleted until then. The window is
an engine constant with no workspace setting. After it, the worker's purge
removes the record for good, workspace by workspace, as the platform rather
than as a member: the record, its index and search terms, its shares, its
history, its change-log entries and the cleared lookups kept for it (below).
It runs hourly, in bounded batches of 100 records per transaction and about
30 seconds per workspace per pass, so a large bin empties over several
passes; a pass with nothing due changes nothing. A record undeleted before
the purge reaches it is never purged: each record is claimed with a write
that checks it is still in the bin.

A plugin that is turned off hides its objects with their recycle bins, so
the purge passes over their records, and over a master with such records
among its details, however long they have been deleted. Once the plugin is on
again they are purged as any other: after 15 days in the bin, counted from
the deletion.

A workspace kept only on a device has no worker. The app purges it by the
same rules once its [removal date](device.md#emptying-the-recycle-bins)
has come. A synced device purges nothing itself.

What the purge leaves and adds:

- Audit entries and published events of the record's life stay, as all
  evidence does. Each purge transaction writes one audit entry for the
  workspace, `records.recycle_bin.purged`, with no actor, the `system`
  source, the records it removed by object, the cut-off and
  `retention_days`, and one `platform.objects.record-purged.v1` event per
  record (see [Events](events.md)).
- A record elsewhere still pointing at a purged record (one undeleted while
  its target stayed in the bin) loses the value, as an update with the
  `system` source, no `updated_by`, a history entry and an `updated` change.
  Details of a purged master are purged with it, since they could never be
  restored.
- `GET /objects/changes` pages carry `purges`, the number of purge
  transactions that removed records in the workspace. A purged record leaves
  no change behind, so a synced device that sees `purges` move asks for its
  revocation set, which now includes the records in its recycle bin (see
  [Device sync](#device-sync)).

Deleting a record clears the lookups and related-to values that point to it,
each as an update of the referencing record, as before. Undeleting it puts
each cleared value back (ADR 0035 G3, as Salesforce does) where the
referencing record is out of the recycle bin and has not written that field
since: setting the field to anything, clearing it again included, counts as
a change. Each restore is an update of its own with the next version, a
history entry with the `system` source, an `updated` change naming the
field and a `record-updated` event; validation rules, lookup filters, field
permissions and automations do not apply, as they do not to the clear. A
cleared value is skipped when the referencing record changed the field
(`changed`), is in the recycle bin (`deleted`), or the field or its object
is no longer in service (`field_removed`), or when putting it back in a
hierarchy lookup would make a cycle or a chain deeper than ten levels
(`hierarchy`); skipped values are named, with
their reason, in a `records.lookups.restore_skipped` audit entry. Details
undeleted with their master get their cleared values back the same way:
the master and every detail coming back with it are restored first, and the
cleared values after, so links between them (a detail to another detail or
to its master, the master to a detail) survive.
What was kept for a record is forgotten once it is undeleted, whether each
value came back or not, or when it is purged.

`POST .../records/{id}/undelete` answers with the record and
`lookups_restored`: `{"restored": 2, "skipped": 1, "skipped_by_reason":
{"changed": 1}}`. These are counts only, since the member may not be able
to read the records involved. A synced device's own undelete answers
without it; the server restores the values when the undelete is pushed and
the device takes them with the next pull.

### The workspace's one recycle bin

| Method and path | Purpose |
| --- | --- |
| `GET /recycle-bin/records` | Deleted records of every object, as far as the member may see them |
| `GET /recycle-bin/types` | The objects with such a record, to filter by |
| `POST /recycle-bin/delete/preview` | What [deleting some for good](#deleting-for-good) would take |
| `POST /recycle-bin/delete` | Deletes them for good |
| `GET /recycle-bin/empty` | What [emptying it](#emptying-it) would take |
| `POST /recycle-bin/empty` | Empties the next batch |

They lie directly under the workspace, beside `/objects` (ADR 0056), and
answer alike on a server and on a device.
[API clients](#api-clients) are refused them, as any route outside the
object routes: they read each object's bin with `?status=deleted`.

A member sees a deleted record if they could read it were it live: object
permission, then ownership, the reporting line and shares, with
`records.view_all` and `records.modify_all` seeing every record. Having
deleted a record gives no right to see it. A detail follows its first
master, also while that master is in the bin; every other route hides a
detail whose master is deleted. Nothing says that there are records the
member cannot see: there is no total, `types` names only objects with a row
for them, `linked` counts only records they may read, and a cursor holds the
place of a row they see. Records of deleted objects and of turned-off
plugins are not listed.

`GET /recycle-bin/records` takes these parameters, and answers
`400 validation.failed` to any other:

| Parameter | Meaning |
| --- | --- |
| `type` | One object, by API name. One that is unknown, that the member may not read, that is out of service or that is another workspace's answers the same `404 resource.unavailable` |
| `search` | Text in the name, upper or lower case, at most 100 characters |
| `deleted_by` | `me`: only what the member deleted |
| `sort` | `-deleted_at` (deleted last first, the default), `deleted_at` (next to be removed first) or `name` |
| `limit` | 1 to 200, 50 by default |
| `cursor` | `next_cursor` of the page before, with the same parameters |

```json
{"data": [
  {"id": "0a4000000000001AB", "object": "custom:visit", "label": "Visit",
   "name": "January", "version": 3,
   "deleted_at": "2026-12-20T09:00:00Z",
   "deleted_by": {"id": "0190a6f2-27f8-7c55-a2a9-8e6a1e0f4b10", "name": "Ana"},
   "kept_until": "2027-01-04T09:00:00Z", "kept_reason": null,
   "can_restore": false, "linked": 0,
   "belongs_to": {"can_restore": true, "id": "0a2000000000003CD",
     "object": "custom:plan", "label": "Plan", "name": "Boiler cover",
     "version": 5}}],
 "next_cursor": null}
```

- A search looks through at most 5,000 of the member's rows in a request. It
  can answer fewer rows than `limit`, or none, with a `next_cursor`: ask
  again with it to carry on. The bin is searched to its end when
  `next_cursor` is `null`.
- `kept_until` is 15 days after the deletion, or, in a workspace kept only on
  a device, the [removal date](device.md#emptying-the-recycle-bins) when that
  is later. It is `null` with the `kept_reason` `no_removal_date` while such a
  workspace has no date. It is also `null` for a record tied to records of a
  plugin turned off, which is kept until the plugin is on again:
  `kept_reason` is then `feature_off` for members with `records.modify_all`,
  and `null` for others.
- `can_restore` says whether the member may restore the record now, by itself,
  with `POST .../records/{id}/undelete` and this `version`.
- `linked` is how many records deleted with it come back with it. They have
  no row of their own while the record they were deleted with is in the bin.
- `belongs_to` is `null` unless a master of the record is in the bin too, so
  that the record cannot come back alone. The master is named only when the
  member may read both it and the master-detail field, and may restore both
  records: restore the master first, then the record. Otherwise it is
  `{"can_restore": false}`, which says only that something it belongs to is
  deleted. That is also the answer while two masters of the record are in
  the bin, since restoring one of them does not bring it back.

`GET /recycle-bin/types` answers `{"data": [{"object": "custom:visit",
"label": "Visit", "plural_label": "Visits"}]}`, by plural label.

#### Deleting for good

Only for a member holding `records.modify_all` who is there themselves, in a
browser session or on the phone that alone keeps the workspace (ADR 0056
§5). Others get `403 auth.permission_denied`, or `403
recycle_bin.in_person_only` where something acts for the member. A bearer
token is refused before that, with `403 auth.client_route_denied`. A synced
phone answers `403 sync.server_only`: the server decides. All this goes for
the questions too, and for emptying.

First the question. `POST /recycle-bin/delete/preview` takes 1 to 100
records, each once, as the list showed them:

```json
{"records": [{"object": "custom:job", "id": "0010000000000031a2", "version": 4}]}
```

It answers with one entry for each, in the same order. `linked` is how many
other records in the bin go with it: every detail, those deleted separately
and those with a second master included. The outer `linked` counts each of
them once, and none that was chosen itself:

```json
{"data": [{"object": "custom:job", "id": "0010000000000031a2", "linked": 3}], "linked": 3}
```

`POST /recycle-bin/delete` takes the same with the `linked` each was shown
with, and answers `200` with what became of each. `deleted` is every record
that went, the linked ones included:

```json
{
  "data": [
    {"object": "custom:job", "id": "0010000000000031a2", "deleted": true, "linked": 3},
    {"object": "custom:job", "id": "0010000000000032b7", "deleted": false,
     "error": {"code": "recycle_bin.restored"}}
  ],
  "deleted": 4
}
```

Each record goes with its linked ones in a transaction of its own, so one
that stays stops no other. A record that stays says why, in the preview as
well where it can be known:

| Code | Meaning |
| --- | --- |
| `resource.unavailable` | It is not there: unknown, of another type, of an object out of service, or gone already |
| `recycle_bin.restored` | It is out of the bin |
| `records.version_conflict` | It is not at the version that was shown, as after a restore and a second deletion |
| `recycle_bin.linked_changed` | More would go with it than was shown, or a detail of it is out of the bin: ask again |
| `recycle_bin.feature_off` | It is tied to records of a turned-off plugin: turn that on first |
| `platform.unavailable` | The server failed after others had gone; the rest was not tried |

What goes is what the [purge](#recycle-bin) removes. A record that went with
another of the same request answers `"deleted": true` with `"linked": 0`,
and counts once in `deleted`. Sending a request again is safe: what went
answers `resource.unavailable`, and no second audit entry is written. A body
of another shape answers `400 validation.failed`, and nothing is done.

#### Emptying it

`GET /recycle-bin/empty` answers with the moment and the counts to ask the
member about:

```json
{"cutoff": "2026-12-24T10:15:00.123456Z", "count": 214, "linked": 31, "unrestorable": 6, "staying": 2}
```

`count` is every record that would go. Of those, `linked` were deleted with
another that is in the bin as well, so they have no row of their own, and
`unrestorable` are of deleted objects, which the list does not show and
nothing can restore. `staying` are those tied to a turned-off plugin, and
are not in `count`.

`POST /recycle-bin/empty` with `{"cutoff": "...", "count": 214}` removes the
first batch, in one transaction:

```json
{"deleted": 103, "feature_off": 2, "remaining": 111, "next_cursor": "eyJ0Ijo..."}
```

Send the same `cutoff`, `remaining` as the `count` and `next_cursor` as the
`cursor` for the next, until `next_cursor` is `null`. A batch is 100 records,
and more when the last of them takes its details with it. `feature_off` is
how many this batch passed over; a batch can remove none and still have a
next. Records deleted after the cut-off stay, and so does what is left when
the caller stops.

Before a batch removes anything it counts again. Where the first finds any
other number than `count`, or a later one more than `count`, it answers `409
recycle_bin.changed` and removes nothing: ask the member again. Records
restored while it runs only leave fewer. A cut-off ahead of the server's
clock answers the same, and a cursor that is not one `400
validation.failed`. A batch whose answer was lost can be sent again: the
first is then refused as changed unless it had removed nothing, and a later
one takes what follows its cursor.

## Change data capture

`GET /objects/changes` returns the workspace's change log after `after`
(ADR 0018): `data` holds `position`, `object`, `record`, `kind` (`created`,
`updated`, `deleted`, `undeleted`), the changed `fields` by name (an
archive or unarchive is an `updated` entry naming `archived_at`, as an
owner change names `owner`),
`changed_at`, `changed_by` and `correlation_id`; `next_after` is where to
resume and `head` the newest position. Positions are gap-free and in commit
order. Only changes to records the caller can currently see are returned,
but `next_after` still moves past the others. `object` limits the page to
one object, and `limit` takes 1 to 200. Entries never carry values; read
them through the record API.

`GET /objects/changes/stream` sends the same entries as server-sent events
(`event: change`, `id:` the position), resuming after `after` or the
`Last-Event-ID` header. Streams end after 15 minutes; reconnect with
`Last-Event-ID`. Changes are kept for 72 hours: a position older than that
returns `410 changes.position_expired` (or an `expired` event on a stream),
and the client resynchronises with `status=any&sort=touched_at&touched_after=`
lists.

Each page also carries `metadata_version`, the workspace's definitions
version (ADR 0024). It increases with every change to an object, field,
object permission, validation rule, automation or quick action, and never with record
changes, which leave no entry for definitions. It is read after the page's
entries, so it is never older than the definitions they were made under. A
stream sends `event: metadata` with `{"metadata_version": n}` before the
first entries and again whenever the version moves. These events have no
`id:`, so `Last-Event-ID` stays a log position. A synced client fetches
definitions again when the version moves, before it applies the entries
that follow.

Each page also carries `access_version`, for the member who asked (ADR
0024, "Access that changes without a definition"). It is a short text
that differs whenever what the server describes to this member may differ
while no definition moved: a role of theirs gained or lost a permission,
or they were put in or taken out of a role. Treat it as opaque and compare
it only with the one before. The server derives it at each request from
the workspace, the member, their permissions and their role ids, which
their own profile already tells them (`GET /devices/current`), and from
nothing about any other member, so it holds no count of changes made
elsewhere. Two members never share a value, and a member's value returns
to an earlier one when their access does. The `metadata` event of a
stream carries it too, as `{"metadata_version": n, "access_version":
"…"}`, and is sent again when it differs. A stream looks the member's
roles up as it polls but keeps the permissions its request began with, so
a change to what a role holds shows on the next request, not on a stream
already open. For the same reason a stream's value, after a role change
that also changed the member's permissions, can be one no request would
give: take a stream's value that differs as a signal only, ask for a page
(`GET /objects/changes?limit=1`), and compare and keep that page's value.
A synced client fetches definitions again when the value
differs from the one it last fetched them under, as it does when
`metadata_version` moves, and then asks for the revocation set. A client
that does not know the field ignores it. A server older than the field
sends none, and the client then follows `metadata_version` alone.

## Device sync

The change log omits records a member can no longer read, so it cannot
tell a device to drop them. `POST /sync/revocations` takes the records a
device holds, `{"records": {"custom:deal": ["a0B…", …]}}`, and returns
those the caller can no longer read: `{"revoked": {"custom:deal": […]}}`.
A record is revoked when its object is gone or no longer readable, or when
the record is missing (never made, or purged from the recycle bin) or no
longer shared with the caller (ADR 0024 §4). A record in the server's
recycle bin is not revoked: the device takes its deletion from the change
log, and keeps it in its own bin until the purge removes it. A device names
the records in its recycle bin too, and asks again whenever a change page's
`purges` moves (ADR 0035 G2). Records are read as the caller through the query language, so
sharing and object permissions apply as they do to a query. Objects with
nothing revoked are left out. A request names at most 1,000 record ids
(`400 sync.manifest_too_large`), so a device with more sends its replica in
several requests.

A synced device takes its definitions from the routes above: `GET
/objects/assistant-policy`, `GET /objects`, then `GET /objects/{api_name}`,
its validation rules, its quick actions and its before-save automations
(`GET /objects/{api_name}/before-save-automations`: the active ones that
set only the record's own fields and are safe to run twice, readable by
every member who reads the object, without those that name a field hidden
from the caller) for each object, whenever a change page's `metadata_version` is newer than the one it
applied, or its `access_version` differs from the one it applied them under. It reads each changed record with `include_deleted=true`, and pushes
its queued changes as composite requests (ADR 0024). A related-to field
keeps, on the device, only the objects of its allowlist the device holds.
A field the device does not have yet is left out when it holds none of
them; one it already has keeps an empty allowlist instead, so nothing can
be chosen for it offline until an allowed object returns. Values to other
objects are kept as the server sent them and new ones are refused
offline, so the server decides them on push. Device clients ignore `related_objects` as
they do `related`.

The device runs the before-save automations offline; one that does not
compile against its definitions is left to the server, which runs every
automation again on push.

A device asks `GET /sync/pins` after new definitions, after a reconnect,
and otherwise at most every fifteen minutes by the wall clock; a failure
there never stops its sync. It answers the ids of the records the caller's device pins
keep, by object, with their lookups and children:
`{"pinned": {"platform.fieldservice:visit": ["a0V…"], …}}`. It runs each
pin's query as the caller, up to the pin's cap, so it never names a record
the caller cannot read. A device fetches in full each pinned record it
does not hold, after the pull.

A composite create or update from a device's push may carry
`"device_clock": {"fields": [...], "sent_at": "…", "trusted": {"boot":
"…", "since_boot_ms": n}, "changed": {"<field>": {"boot": "…",
"since_boot_ms": n}}}` (`trusted` and `changed` optional): the
date-and-time fields that a before-save `NOW()` set with the device's
clock, and the trusted reading when each was set. The record's audit entry
records `device_clock` with `asserted_by: "device"` for the fields the
operation sent, the change wrote, the server's own before-save automations
set from `NOW()` and the record kept as sent, with the device's clocks,
the server's receive time, the readings at each change and, from the same
boot, `elapsed_before_send_ms`. A kept value later than the receive time
is listed under `after_received`. Only a synced device's push may send it;
any other request has that operation refused (`400 validation.failed`,
issue code `sync.device_clock_not_accepted`). A malformed marker, or one
naming anything but a date-and-time field of the object that the caller
may read, is refused with issue code `sync.device_clock_invalid`; a field
hidden from the caller is answered exactly as one the object does not have
(ADR 0041 §8).

A device pushes a record's offline changes one step at a time: they merge
into one update until a change writes again a step field (the object's
path field, or a field its update quick actions preset) that an earlier
one in the update wrote, which starts the next update, sent in the next
composite request. An owner change, or a lookup to a record that reaches
the server only later, ends a step before it. A step that cannot go whole,
or that the server refuses for anything but a version conflict, leaves the
record's remaining changes to go as one update with its current values. A
record made offline goes as one create with its final values.

### Reviewing sync conflicts on a device

When a push meets `records.version_conflict`, or a pull meets the member's
edits not yet pushed, and a field both sides changed differently needs the
member's choice, the device keeps the server's copy for review (ADR 0036
slice 2, ADR 0041 §8) in the replica's `replica_conflicts` table. The
device's bridge answers three routes for it; the server answers none, and
only a replica's UI contributions carry `"sync_conflicts": true`, so the
web shell offers the review only there.

- `GET /sync/conflicts` lists the member's conflicts in the order they
  were first held (held again, a conflict keeps its place and takes the
  newer server copy): for each record its object, id, name and object
  label, when and by whom the server's copy was saved, a delete conflict
  if any (`deleted_here` or `deleted_on_server`), and per field the `start`
  value both sides began from, the `office` (server) value and the
  member's (`mine`), with whether the member may still change it once the
  office's copy is taken (its owner and sharing, and their field access
  now). Only fields the member may read now are listed; `hidden` counts
  the member's changes to fields they may no longer read, which are
  dropped and never named (a change to a field that has left the device
  went with it and is counted by the drafts notices' `dropped`
  instead). A `names` map names the members and records the
  values point at. A record the member can no longer read (reassigned,
  unshared, its object gone) is listed as `{"object", "record_id",
  "held_at", "available": false}` with nothing else: the replica empties
  the held copy when the record leaves it. When the member's unsent
  changes to it were kept as their draft as that record left (ADR 0036
  §10), and only then, the entry adds `"kept_draft"`, that draft's id; a
  kept draft from an earlier departure of the same record is never named.
  Removing the conflict leaves the draft.
- `POST /sync/conflicts/{object}/{record_id}/settle` takes `{"choice":
  "mine"}`, `{"choice": "office"}` or `{"choice": "fields", "fields":
  {"<field>": "mine" | "office", …}}`, naming every listed field and no
  other (`400 sync.choice_invalid`). A delete conflict also takes
  `"keep_deletion": bool`, which `fields` requires (`400
  sync.choice_invalid`); `mine` and `office` default to keeping the
  member's or the office's side. It is the replica's ordinary settle: the
  device takes the server's copy and makes the kept changes again as the
  member's own edits, which the next sync pushes, so the server checks
  permissions, sharing, field permissions and validation again and audits
  them. A change the member may no longer make, conflicting or not, is
  dropped rather than refused, and the answer names it in `dropped`
  (`{"field", "label"}`, `deleted` for a deletion) and counts changes to
  unreadable fields in `hidden`. `office` keeps none of the member's
  changes, so it always settles. Values the record's rules refuse answer
  `400 validation.failed` with the issues by field. `404
  sync.conflict_not_held` when none waits for that record; `409
  sync.conflict_unavailable` when the record is no longer available.
- `DELETE /sync/conflicts/{object}/{record_id}` removes a conflict on a
  record that is no longer available (`409 sync.conflict_available`
  otherwise). The member's changes to such a record were not sent, and
  this change does not keep them; the device drafts of ADR 0036 slice 3
  keep them as a draft.

A locked replica answers `409 sync.lease_expired` on all three.

## Query

`GET /query?q=…` runs the record query language (ADR 0019) as the caller:

```text
SELECT name, custom:stage, custom:amount, custom:account.name
FROM custom:deal
WHERE custom:stage IN ('won', 'negotiation') AND custom:close_date = THIS_MONTH
ORDER BY custom:amount DESC
LIMIT 500
```

- Names are API names; standard fields are `id`, `name`, `owner`,
  `created_at`, `created_by`, `updated_at`, `updated_by`, `touched_at`,
  `version`, `is_deleted`, `deleted_at`, `archived_at` and, while the
  object has notes on, `notes`, which is selected only. A dot follows a
  lookup, up to three hops, or names a part of an address field
  (`custom:site.locality`).
- Conditions: `=`, `!=`, `<`, `<=`, `>`, `>=`, `IN`, `NOT IN`, `LIKE`,
  `NOT LIKE`, `= null`, `!= null`, and `INCLUDES` / `EXCLUDES` for
  multi-select picklists and text lists, with `AND`, `OR`, `NOT` and parentheses. Text
  compares without case. A negated condition includes records without a
  value.
- Literals are typed: `'text'`, numbers, `true`, `false`, `null`, dates
  (`2026-10-11`), date-times (`2026-10-11T09:30:00Z`) and `TODAY`,
  `YESTERDAY`, `TOMORROW`, `THIS_WEEK`, `LAST_WEEK`, `NEXT_WEEK`
  (weeks start on Monday), `THIS_MONTH`, `LAST_MONTH`, `NEXT_MONTH`,
  `THIS_YEAR`, `LAST_N_DAYS:n` and `NEXT_N_DAYS:n`, in the
  [workspace's time zone](#workspace-settings). A date means the whole day
  or period: for a date-time field it runs from midnight to midnight in
  that time zone, and for a date field it is the calendar day. `TODAY`
  compares like a date, so `(custom:start = null OR custom:start <= TODAY)
  AND (custom:end = null OR custom:end >= TODAY)` holds for a relationship
  that is current, or has no dates. Lookup filters and list views take the
  same conditions.
- `$me` is the member running the query, as a user ID, wherever a user ID
  compares: `owner = $me`, `created_by IN ($me, '…')`. The engine
  supplies it from the signed-in member, never
  from the request: a saved report or a dashboard card with `$me` shows
  each member their own records, whoever wrote or installed it. A caller
  that is no member (the platform, a plugin installer) owns nothing, so
  `owner = $me` matches no record for it. In a lookup filter it is the
  member writing or picking (see Related lists and lookup filters). Elsewhere `$me` is
  `query.value_invalid`; any other `$name` is `query.syntax`.
- `$record.id` is the record being edited, in a lookup filter only
  (ADR 0045 E1); anywhere else it is `query.value_invalid`. It compares
  with `id` or a lookup.
- `id IN (SELECT field FROM object WHERE …)`, or `NOT IN`, keeps the
  records named by one field of another object's records (ADR 0045 E1).
  The field before `IN` is `id` or a lookup, and the subquery selects
  `id` or a lookup that names records of the same object. The subquery
  reads its object as the caller: only records they see count, deleted
  and archived ones never do, and it names only fields of its own object
  that they read, without following lookups. A subquery holds no
  subquery, and a query holds at most two. Problems are
  `query.subquery_invalid` for what it selects, `query.object_unknown` for
  an object the caller cannot read, and `query.too_complex`.
- `WHERE`, `ORDER BY` and `GROUP BY` take standard fields, lookups and
  indexed fields only (`query.field_not_indexed` otherwise); any field can
  be selected.
- Aggregates: `COUNT()`, `COUNT(field)`, `SUM`, `AVG`, `MIN`, `MAX`, with an
  optional alias and `GROUP BY` on up to three fields. Grouped text values
  come back as their lowercase key.
- Sharing applies to the object and to every relationship hop, so a hidden
  parent never matches a condition and its selected fields are `null`.
  Archived records are left out, as lists leave them out:
  `include_archived=true` adds them, and `include_deleted=true` adds records
  in the recycle bin, archived or not. A cursor works only with the flags it
  was issued with.

The response holds `object`, `columns` (`key` and `type`), `data` (rows keyed
by each selected item or alias; record rows always carry `id`) and
`next_cursor`. Record queries page with `cursor` and `page_size` (1 to 200,
default 200); a cursor only works with the same query. Problems are
`400 validation.failed` with `field: "q"`, a stable code
(`query.syntax`, `query.object_unknown`, `query.field_unknown`,
`query.field_not_indexed`, `query.formula_not_filterable`,
`query.relationship_unknown`, `query.subquery_invalid`,
`query.operator_invalid`, `query.value_invalid`, `query.too_complex`,
`query.too_many_groups`, `query.cursor_invalid`) and a detail naming the
position; a query that runs past its time limit returns
`503 query.timeout`. Limits are listed in ADR 0019.

## Validation rules

Per-object rules (ADR 0021) live at `/objects/{object}/validation-rules`.
`GET` lists them: every rule for administrators with `objects.manage`, and
the active rules for anyone else who can read the object, so a synced device
checks them offline. Administrators create one with `POST`, and change or
remove one with `PATCH` / `DELETE …/validation-rules/{name}` and
`expected_version`.

```json
{"name": "won_needs_close", "condition": "ISPICKVAL(custom:stage, 'won') && ISBLANK(custom:close_date)",
 "message": "Won deals need a close date", "error_field": "custom:close_date", "active": true}
```

- `condition` is a formula that is **true when the record is wrong**. It is
  type-checked when saved; problems are `400` with `rules.condition_invalid`
  and the position. Other codes: `rules.name_invalid`,
  `rules.message_invalid`, `rules.field_unknown`, `rules.limit_reached`
  (100 per object) and `409 rules.duplicate_name`.
- The language has numbers, text, booleans, dates and date-times; fields by
  API name, following lookups with a dot (up to three); operators
  `+ - * / & = != < <= > >= && || !`; and `IF`, `CASE`, `AND`, `OR`, `NOT`,
  `ISBLANK`, `BLANKVALUE`, `ISPICKVAL`, `INCLUDES`, `LEN`, `LOWER`, `UPPER`,
  `TRIM`, `LEFT`, `RIGHT`, `MID`, `CONTAINS`, `BEGINS`, `SUBSTITUTE`,
  `TEXT`, `VALUE`, `ABS`, `FLOOR`, `CEILING`, `ROUND`, `MOD`, `MIN`, `MAX`,
  `TODAY`, `NOW`, `DATE`, `DATEVALUE`, `YEAR`, `MONTH`, `DAY`, `ADDMONTHS`,
  `REGEX`, `ISNUMBER`, `FIND`, `LPAD`, `RPAD`, `SQRT`, `EXP`, `LN`, `LOG`,
  `TRUNC`, `WEEKDAY`, `DATETIMEVALUE`, `PICKLISTWEIGHT`,
  `PICKLISTOUTCOME`, `ISNEW`, `ISCHANGED` and `PRIORVALUE`. Formula fields
  can be used like other fields; their formulas are inlined, with cycles
  refused.
- `PICKLISTWEIGHT(field)` and `PICKLISTOUTCOME(field)` read a single-value
  picklist's current option (ADR 0037 §1), on the record or through
  lookups: its weight, a number (blank when the option has none), or its
  outcome, `open`, `positive` or `negative`. Both are blank when the field
  is blank or holds a value that is no longer an option. They follow the
  options as they are when the formula runs, so changing a weight changes
  the results.
- Active rules run on every create, update and owner change. A save that
  breaks rules fails with `400 validation.failed`; each broken rule is an
  error with `code: records.validation_rule`, its message, and its
  `error_field` or `record`. A rule that cannot be evaluated (division by
  zero, an invalid date) reports `records.validation_rule_error` and also
  blocks the save.
- A `RELATEDCOUNT` is counted only when the rule's evaluation reaches it,
  reading the related records a page at a time: at most 2,000 that meet
  its condition, out of at most 20,000 read. A rule that would count more
  reports `records.validation_rule_too_many`, with a message that names no
  rule, and blocks the save. Writing a rule
  that counts an object's records needs `objects.manage`, or read and view
  all on that object (`400 rules.counting_not_allowed`); a plugin's rule
  counts only its own objects or a dependency's
  (`rules.counting_outside_plugin`).
- Rules read lookup targets whatever the saving member can see.
- Deleting a field an active rule needs fails with
  `409 objects.field_in_use`.

## Quick actions

Per-object shortcuts (ADR 0032) live at `/objects/{object}/quick-actions`.
`GET` lists them by `position`, then `name`, to anyone who can read the
object; to anyone else the object is unknown. Administrators with
`objects.manage` create one with `POST`, and change or remove one with
`PATCH` / `DELETE …/quick-actions/{name}` and `expected_version` (in the
body for `PATCH`, as a query parameter for `DELETE`). An action grants
nothing: running it uses the normal record create and update APIs.

```json
{"name": "add_contact", "label": "Add contact", "kind": "create", "position": 1,
 "target_object": "custom:contact", "target_field": "custom:account",
 "fields": ["name", "custom:email"], "presets": {"custom:role": "buyer"}}
```

- `kind` is `update` (a short form of this object's fields) or `create` (a
  form for a child record). A create action names its `target_object` and
  `target_field`, an active lookup or master-detail field on that object
  pointing to this one, or a related-to field whose allowlist names this
  object, which is set to the current record; an update
  action has neither. `kind`, `target_object` and `target_field` cannot
  change; `PATCH` takes `label`, `position`, `fields` and `presets`.
- `name` is `[a-z][a-z0-9_]{0,62}` and unique per object; `label` is 1 to
  80 characters; `position` is 0 or more and defaults to after the
  existing actions.
- `fields` lists 0 to 20 distinct field API names, the record name as
  `name`, of this object for `update` and of the target object for
  `create`. `presets` maps up to 20 such fields to constant values, checked
  and normalised as record values are; a preset need not be in `fields`.
  An `update` action with presets may list no fields: it runs on one press.
  Deleting the last field an action asks for deletes the action, rather
  than turning it into one that runs on one press.
  Formula and roll-up summary fields, and a create action's `target_field`,
  cannot be chosen or preset.
- Problems are `400` with `quick_actions.name_invalid`,
  `quick_actions.label_invalid`, `quick_actions.position_invalid`,
  `quick_actions.target_required`, `quick_actions.target_not_allowed`,
  `quick_actions.target_object_unknown`,
  `quick_actions.target_field_invalid`, `quick_actions.fields_invalid`,
  `quick_actions.presets_invalid`, `quick_actions.field_duplicate`,
  `quick_actions.field_unknown`, `quick_actions.field_not_allowed` (on
  `fields.{field}` or `presets.{field}`), a record value code such as
  `records.value_type` on `presets.{field}`, `quick_actions.limit_reached`
  (10 per object) and `409 quick_actions.duplicate_name`.
- The web record page shows the actions in this order next to Edit and
  Delete: an update action only on records the member may edit, a create
  action only when the member may create the target object. An update
  action's form shows only its `fields` and saves their changes with all
  of its presets through the record update API; a create action's form
  shows its `fields` with the `target_field` set to the current record,
  read-only, and sends its presets, shown or not, on create. A preset field
  the form also shows starts at the preset, and the member may change it.
  Administrators manage the actions in the Object Manager.
- `offered_when` (optional, `null` by default) is `{"field": "…", "values":
  ["…"]}`: one of the object's single-value picklists and 1 to 50 of its
  values. An update action with one is offered, and runs, only while the
  record's value is among them; problems are
  `400 quick_actions.offered_when_invalid`. `PATCH` takes it too, and
  `null` clears it.
- `plugin` names the plugin that declared the action in its manifest
  (`null` for a workspace's own). `confirm` is `true` for an action whose
  manifest says it always asks for a second press before it runs; the
  record page and cards then show Confirm after the first press. A
  plugin's actions are kept in line with
  its manifest on every install and upgrade, and `PATCH` and `DELETE` on
  them are `409 objects.plugin_owned`. Validation rules carry the same
  `plugin`; on a plugin's rule, `PATCH` takes only `active`, and only from
  an administrator with `objects.manage` (`403` otherwise): customising the
  object is not enough. The change is audited as any rule change is.
- `POST /objects/{object}/records/{id}/quick-actions/{name}` runs an
  update action on a record as the caller, with
  `{"expected_version": 3, "values": {"custom:notes": "…"}}`: `values`
  holds only fields in the action's `fields`
  (`400 quick_actions.field_not_in_action` otherwise), the presets are
  applied over them, and the record is saved through the normal update,
  with its permissions, field-level security, validation rules,
  automations, history and audit, recorded with the action as its source.
  It answers the saved record. A caller who may not edit the record gets
  `403 permission.denied`; an action not offered on the record now
  `409 quick_actions.not_offered`; a stale version
  `409 records.version_conflict`; an unknown or create action
  `404 resource.unavailable`.
- `GET /objects/{object}/records/{id}/quick-actions/{name}/message?locale=pt-PT`
  writes the message an action prepares (ADR 0041 §9), as the caller, and
  answers `{"status": "ready", "to": "+351912345678", "body": "…"}`, or a
  status with nothing else: `no_number` (no number the caller may use),
  `not_here` (on a synced device only: a record the message needs is not
  on the device) or `unprepared` (the stored text no longer reads, or the
  message comes out empty). `to` is an optional `+` and 7 to 15 digits;
  `body` is plain text of 1 to 300 characters. A field or referenced
  record the caller cannot read is left out of both. It changes and
  records nothing, and answers `Cache-Control: private, no-store`. A
  synced device answers from its replica, offline included. An unknown action, one with no message, or a record the
  caller cannot read is `404 resource.unavailable`. An action's
  `message` (`{"to": […], "defaults": {"en": "…"}, "body": null}`, or
  `null`) is part of `GET .../quick-actions`; on a `next` card an action
  that prepares one carries `"message": true`.
- `GET /objects/{object}/action-messages` lists those actions for a caller
  who may customise the object (`403 auth.permission_denied` otherwise),
  each as `{"action": {…}, "can_edit": true, "stale": [],
  "merge_fields": […], "merge_fields_truncated": false,
  "max_template_length": 500, "max_length": 300}`. `can_edit` says whether
  the caller may change the text: only with `objects.manage`, and never on
  a synced device, where the text is the server's. `stale` lists the merge
  fields of the workspace's text that are no longer available.
  `merge_fields_truncated` is true when more than 80 exist; the rest can
  still be written. Each merge field is `{"token": "…", "kind":
  "member_first_name", "label": null, "via": null}`, its `token` the text
  to write in a template.
  `PUT /objects/{object}/action-messages/{name}` with
  `{"expected_version": 4, "body": "…"}` saves the workspace's own text, and
  `"body": null` goes back to the plugin's. Both need `objects.manage`:
  the right to customise the object alone is `403 auth.permission_denied`.
  A text that is not one
  paragraph of plain text within the limits is
  `400 quick_actions.message_template_invalid`; a merge field that is not
  offered, `400 quick_actions.message_field_unknown`; a stale version,
  `409 records.version_conflict`.
  `POST /objects/{object}/action-messages/{name}/preview` with
  `{"body": "…"}` answers `{"status": "ready", "text": "…"}`: what that
  text would write, with the caller's own name and workspace and each
  record detail's label between ‹ ›; or `{"status": "unprepared"}` when
  it comes out empty and no message would be prepared. It needs `objects.manage`, is refused as a save of that
  text would be, and saves nothing. A change of the text is audited as
  `objects.quick_action.message_changed` and published as
  `platform.objects.quick-action-message-changed.v1`, with the object, the
  action, the reason (`edited`, `reset`, or `upgrade` when a plugin's
  upgrade dropped a text it no longer fits) and whether the text is the
  workspace's own, never the text. The audit entry alone also holds, for
  the text before and after, `{"sha256": "…", "length": 42}`. The device
  bridge serves all three routes on a standalone workspace, whose one
  member manages it, and the two reads on a synced device.
- Deleting a field removes it from the `fields` and `presets` of the
  actions that use it; an action left with no fields is deleted. Deleting
  a create action's `target_field` or target object deletes the action,
  as does taking this object out of a related-to `target_field`'s
  allowlist, and deleting an object deletes its own actions. Each change publishes
  its quick-action event in the same transaction and moves the workspace
  `metadata_version`, including the related actions a plugin adds.
- A synced device takes each object's actions from this `GET` with its
  other definitions (ADR 0032 §5, #236) and keeps only those it can run
  offline: their `fields` and `presets` are fields the device holds on
  this object and, for a create action, its `target_object` is held and in
  service and its `target_field` still points here. Any other action, such
  as one that names a lookup to an object the member cannot read, or makes
  records of a plugin object suspended with its plugin, stays with the
  server and comes back with what it needs; the sync report lists it as
  deferred. A device answers this `GET` from its replica, with the same
  shape, and refuses action changes with `403 sync.server_only`. Running an
  action on the device is the ordinary local create or update as the
  member, which the server checks again when it is pushed.

## Assistant policy

What a device's assistant bridge (ADR 0034, #234) may reach is object
metadata. Every setting is off until an administrator turns it on, and the
policy only narrows: assistants act as the member, after the member's
permissions and sharing, and the policy grants nothing.

- `GET /objects/assistant-policy` returns the workspace switch with the
  policy of every object the caller can read (every object for holders of
  `objects.manage`):

  ```json
  {"enabled": true, "version": 2, "updated_at": "…", "updated_by": {"id": "…", "name": "…"},
   "objects": [{"object": "custom:deal", "exposed": true, "writable": true, "indexable": true,
                "excluded_fields": ["custom:amount"], "offered_actions": ["close"],
                "version": 3, "updated_at": "…", "updated_by": {"id": "…", "name": "…"}}]}
  ```

  A workspace or object that never had a policy reads as everything off
  with `version: 0` and `updated_at: null`.
- `PATCH /objects/assistant-policy` with `{"expected_version": 2,
  "enabled": false}` turns assistant access on or off for the workspace.
- `GET /objects/{object}/assistant-policy` returns one object's policy to
  anyone who can read the object; to anyone else the object is unknown.
  `PATCH` with `expected_version` changes any of `exposed`, `writable`,
  `indexable`, `excluded_fields` and `offered_actions`; what it leaves out
  stays as it is.
- `exposed`: assistants may find and read the object's records, as the
  member. `writable`: they may create and update them, each change confirmed
  by the member; it requires `exposed`. `indexable`: devices may put the
  records into the phone's search index; it requires `exposed`.
  `excluded_fields` lists the fields, the record name as `name`, whose values
  never enter that index; they apply to the index only, never to assistant
  reads, which field-level security decides. `offered_actions` lists the
  quick actions offered to assistants, at most 10: each requires `exposed`,
  and the object it writes (this object for an update action, the target
  object for a create action) must be `writable`.
- Changes need `objects.manage`, otherwise `403 auth.permission_denied`. A
  plugin's installation never sets the policy, so a plugin object follows the
  workspace's like its sharing model and starts off; a suspended plugin
  object is unknown here too. Problems are `400` with
  `assistant_policy.requires_exposed` (on `writable`, `indexable` or
  `offered_actions.{name}`), `assistant_policy.field_unknown` and
  `assistant_policy.field_duplicate` (on `excluded_fields.{field}`),
  `assistant_policy.action_unknown`, `assistant_policy.action_duplicate` and
  `assistant_policy.action_not_writable` (on `offered_actions.{name}`), and
  `assistant_policy.actions_invalid`; a stale `expected_version` is `409
  records.version_conflict`.
- Fields and actions are kept by id: a deleted field or action leaves the
  policy, and one made again under the same name is not excluded or offered.
  Turning `writable` off takes the create actions of other objects that make
  its records out of their objects' `offered_actions`, each as its own change.
- Each change is audited (`objects.assistant_settings.updated`,
  `objects.assistant_policy.updated`) and publishes
  `platform.objects.assistant-policy-updated.v1` with `scope` (`workspace` or
  `object`) and the settings by API names in the same transaction, and moves
  the workspace `metadata_version`.
- A synced device reads `GET /objects/assistant-policy` with its other
  definitions and keeps each object's policy against its own fields and
  quick actions; names it does not hold are left out, and a server that does
  not answer leaves assistant access off on the device. A device answers both
  `GET` routes from its replica and refuses `PATCH` with `403
  sync.server_only`.

### Assistant writes on push

A create or update in a composite request may carry an assistant marker
(ADR 0034 §6, ADR 0017 "Change source" rule 3 as amended), which only a
synced device's push sends for a change its assistant bridge made:

```json
{"method": "update", "reference": "r0", "object": "custom:deal", "id": "a0B…",
 "expected_version": 4, "values": {"custom:stage": "won"},
 "assistant": {"assistant": "siri", "quick_action": {"object": "custom:deal", "name": "close"}}}
```

- `assistant` is `siri` or `gemini`; any other name makes the request
  invalid. `quick_action`, when the assistant ran one, names the action by
  its object and API name.
- The marker only adds checks. The operation first passes every check it
  would pass unmarked; then, in the same transaction, the server checks its
  current policy: assistant access on, the written object exposed and
  writable, and a named quick action offered on an exposed object and
  writing this object this way (an update action updates its own object, a
  create action creates its target object). Otherwise the operation fails
  with `403 assistant.not_allowed`, and the device keeps the change like any
  write the server refuses.
- Only a request a device's token authenticated may carry it; anything else,
  a device's own command bridge included, fails the operation with `400
  assistant.marker_not_accepted`.
- The change's source is `{"kind": "assistant", "detail": "siri"}` in
  history and audit, and the audit entry keeps the verified device id as
  `device_id` beside it. Events carry only the kind.

## Record drafts

Record forms keep the member's unfinished input as a draft (ADR 0036). A
draft lives on the member's device, never on the server: in the browser,
IndexedDB encrypted with a per-browser key the server holds. A draft is not
a record change: writing one creates no record version, history entry,
event, change-log entry, audit entry or sync push, and saving one is the
ordinary create or update with every check. The server keeps only the
workspace's expiry and each browser's key.

### Workspace settings

`GET /objects/workspace-settings` returns the workspace's settings to any
member; `PUT /objects/workspace-settings` with `{"time_zone":
"Europe/Lisbon", "expected_version": 0}` changes them. Each setting has
its own permission: the time zone needs `objects.manage`, the default
theme `workspace.settings.manage`, address lookup
`maps.settings.manage`, and Allow Add to Contacts
`contacts.export.manage`.

```json
{
  "time_zone": "Europe/Lisbon",
  "effective_time_zone": "Europe/Lisbon",
  "default_theme": "platform.themes:tuga",
  "address_lookup": {"ios": true},
  "contacts_export_ios": false,
  "version": 1,
  "updated_at": "2026-12-20T09:30:00Z",
  "updated_by": {"id": "…", "name": "Hannah Okafor"}
}
```

- `time_zone` (the `workspace.time_zone` setting) is an IANA time zone
  name. `TODAY` and the other relative dates of queries, lookup filters and
  list views, a date literal compared with a date-time, and `TODAY()` in
  formulas, validation rules and automations are read in it.
- Without a choice `time_zone` is null, at `version` 0, and the system's
  time zone is used: the server's on the server, the device's on a device.
  `effective_time_zone` names the one in use. `"time_zone": null` goes back
  to it.
- `default_theme` is the theme members see until they choose their own
  ([ADR 0047](../adr/0047-themes.md) §8): a theme id, `<plugin>:<name>`.
  Null is the built-in theme, and `"default_theme": "original"` is kept as
  null. It need not be offered now: it is kept when its plugin is disabled,
  and the `themes` block of the UI contributions names the built-in theme
  as the default until it comes back. Anything but a theme id returns
  `400 validation.failed` with `settings.default_theme_invalid` on
  `default_theme`.
- `address_lookup` says whether guided create's address box suggests
  addresses from the platform's maps ([ADR 0046](../adr/0046-guided-create.md)
  §4.3), per platform: `ios`, `android` and `web`. Lookup is on by
  default, from the platform's own maps: a platform left out keeps the
  default, `false` turns it off and `true` is on. A change such as
  `{"address_lookup": {"ios": false}}` sets the platforms it names and
  keeps the others; `null` for a platform returns it to the default, and
  `"address_lookup": null` returns every platform to it.
  Another platform, a value other than `true`, `false` or `null`, or an
  empty object returns `400 validation.failed` with
  `settings.address_lookup_invalid` on `address_lookup`. Only the iPhone
  has a provider yet (Apple Maps).
- `contacts_export_ios` is **Allow Add to Contacts**
  (ADR 0052 §2): whether members may
  save a record's person to their iPhone's own Contacts. It is `false`
  by default and is always `true` or `false`. A saved contact leaves the
  workspace and cannot be removed from the phone, so it stays off until
  a holder of `contacts.export.manage` turns it on;
  `"contacts_export_ios": null` returns it to the default, off. Any other
  value returns `400 validation.failed` with
  `settings.contacts_export_ios_invalid` on `contacts_export_ios`.
  Add to Contacts itself is on the record page on iPhone; see
  [Add to Contacts on a device](device.md#add-to-contacts-on-a-device).
- A change names only the settings it changes: one left out keeps its
  value, and one given as null goes back to its default. The caller needs
  the permission of each setting given, or gets `403`. A change that gives
  none returns `400 validation.failed` with `settings.nothing_given`.
- `expected_version` is the version read (0 for the default); a stale one
  returns `409 records.version_conflict`. The settings share one version,
  so a change to either moves it. A name the time zone database
  does not know returns `400 validation.failed` with
  `settings.time_zone_invalid` on `time_zone`; unknown fields are refused.
- A change writes an audit record (`objects.workspace_settings.updated`,
  target `workspace_settings`, with the old and new time zone, default
  theme, address lookup and Allow Add to Contacts) and
  `platform.objects.workspace-settings-updated.v1` in the same transaction,
  and moves the workspace `metadata_version`. It writes no change-log entry.
- The setting is engine metadata in both stores (`workspace_settings`,
  keyed by `tenant_id`, forced row-level security on PostgreSQL). A local
  workspace on a device serves both routes. A synced device answers the
  `GET` from its replica and refuses the `PUT` with `403 sync.server_only`;
  its replica's engine refuses the change too.
- The `GET` answers with `ETag: W/"<version>"`, and a request whose
  `If-None-Match` names the current version gets `304 Not Modified` with
  no body. A synced device asks so on every sync, and again when the
  change stream announces a new `metadata_version`, so it is sent the
  settings only when they changed, and reads them as the server does:
  `TODAY` in the workspace's time zone, the workspace's default theme,
  address lookup and Allow Add to Contacts. Every setting here is one any
  member may read; the device keeps the server's version and writes
  nothing for a version it holds. A server that answers `404` or `403` leaves the device's copy as
  it is, which is the default until a server sends one; a setting a
  server leaves out keeps its default; and a time zone or theme the
  device would refuse is kept as its default.
- The web shell offers the time zone as Settings → Time zone to holders of
  `objects.manage`, the default theme in Settings → Appearance to
  holders of `workspace.settings.manage`, address lookup in Settings →
  Address lookup to holders of `maps.settings.manage`, and Allow Add to
  Contacts as a switch in Settings → Add to Contacts to holders of
  `contacts.export.manage`; on the last two, every other member sees what
  was chosen. The owner of a local workspace on a device holds all four;
  a synced device leaves them out, so there the settings read only.
- `NOW()`, `DATEVALUE`, `YEAR`, `MONTH`, `DAY` and `WEEKDAY` of a date-time
  still read it in UTC.

### Draft settings

`GET /objects/draft-settings` returns the workspace's draft expiry to any
member; `PUT /objects/draft-settings` with `{"expiry_days": 14,
"expected_version": 0}` changes it and needs `objects.manage`.

```json
{
  "expiry_days": 14,
  "default_expiry_days": 7,
  "min_expiry_days": 1,
  "max_expiry_days": 90,
  "version": 1,
  "updated_at": "2026-11-18T09:30:00Z",
  "updated_by": {"id": "…", "name": "Hannah Okafor"}
}
```

- A draft expires `expiry_days` after its last change. Without a change the
  workspace has the default of 7 days, at `version` 0 with `updated_at` and
  `updated_by` null. Browsers compute expiry from the current setting, so
  shortening it removes older drafts at their next sweep.
- `expected_version` is the version read (0 for the default); a stale one
  returns `409 records.version_conflict`. Values outside 1 to 90 return
  `400 validation.failed` with `drafts.expiry_invalid` on `expiry_days`;
  unknown fields are refused.
- A change writes an audit record (`objects.draft_settings.updated`, target
  `draft_settings`, with the old and new number of days) and
  `platform.objects.draft-settings-updated.v1` in the same transaction, and
  moves the workspace `metadata_version`. It writes no change-log entry.
- The setting is engine metadata in both stores (`record_draft_settings`,
  keyed by `tenant_id`, forced row-level security on PostgreSQL). A synced
  device answers the `GET` from its replica and refuses the `PUT` with
  `403 sync.server_only`.
- The web shell offers the setting as Settings → Record drafts to holders of
  `objects.manage`.

### Where drafts live

The workspace's UI contributions (`GET /ui/contributions`) carry a `drafts`
block naming where the shell keeps drafts, with the expiry and the limits:

```json
"drafts": {"store": "browser", "expiry_days": 14, "max_drafts": 50, "max_bytes": 1048576}
```

The server always says `browser`. A host that sends no block (or `null`)
keeps no drafts, and forms behave as before. The device bridge says `host`,
with the expiry its replica took from the server, and keeps drafts in the
replica through the routes below (ADR 0036 §10). The block is part of the
contribution `revision`, so a changed expiry reaches open shells on their
next revalidation. Limits: 50 drafts per member per workspace in one browser
(new forms then stop autosaving; nothing is evicted), and 1 MiB per draft
document before encryption.

### Drafts on a device

The device bridge (never the server, until ADR 0036 §12) answers these
routes as the signed-in member, over the workspace's encrypted replica:

| Route | What it does |
| --- | --- |
| `GET /drafts` | The member's drafts, newest first, as `{"data": [...]}`. |
| `DELETE /drafts` | Discards all of them (`204`). |
| `GET /drafts/{draft}` | One draft, or `404 drafts.not_found`. |
| `PUT /drafts/{draft}` | Writes a form's whole draft (below). |
| `DELETE /drafts/{draft}` | Discards one (`204`, also when it is not there). |
| `POST /drafts/sweep` | Deletes drafts past the expiry now, by the lease's trusted time: `{"expired": 1}`. |
| `GET /drafts/notices` | The counts for the next notice: `{"expired": 0, "dropped": 0, "kept": 1, "returned": 0, "unrestored": 0}`. `dropped` counts the member's unsent changes that went with a field that left the device, with no field and no value; the shell shows one sentence for it, not the number. `returned` counts the records whose unsent changes were handed back because the member may no longer change those fields (below). `unrestored` counts the records the member restored on the device that left it before the restore was sent: deleted for good or purged on the server, or no longer theirs to see, which the device cannot tell apart. |
| `POST /drafts/notices` | Acknowledges the counts shown, `{"expired", "kept", "dropped", "returned", "unrestored"}` (non-negative; each optional), and answers what is left. |

On a synced device, the drafts of an object the member can no longer read
(the server no longer describes it to them, so the replica holds it as
retired) are left out of `GET /drafts`, and `GET /drafts/{draft}` answers
`404 drafts.not_found` for them, the `kept` draft of a record of that
object included. They are not deleted: they are listed again if the
object returns, and expire like any other draft (ADR 0024, "Access that
changes without a definition").

A draft is `{"id", "key", "kind", "object", "changed_at", "revision",
"writer", "size", "document"}`, with `changed_at` in milliseconds by the
device's clock. `PUT` takes `{"key", "kind", "object", "document",
"expected_revision", "writer"}`, where `expected_revision` is 0 for a new
draft, and answers the stored draft. The same write again from the same
writer, as after a lost answer, answers the stored draft and changes
nothing. Refusals:

- `409 drafts.revision_conflict`: another tab or view wrote a newer
  revision;
- `409 drafts.key_changed`: the draft exists with another `key`, `kind`
  or `object`, which never change;
- `422 drafts.limit`: a new draft past 50 form drafts (existing drafts keep
  saving; nothing is evicted);
- `413 drafts.too_large`: a document over 1 MiB, or a body over the
  route's single limit of 1 MiB + 16 KiB, which is refused before it is
  read;
- `422 drafts.invalid`: a malformed body, or a `kind` other than `edit`,
  `action` or `create`;
- `409 drafts.kept_read_only`: the draft is a `kept` one (below);
- `409 sync.lease_expired`: the replica is locked (ADR 0024 §4); drafts are
  unavailable, not deleted, until the next sync. The sweep and the
  notices answer the same, so nothing expires on a clock the lease does
  not trust.

Requests for another workspace answer `404 workspace.not_found`, and every
query names the signed-in member, so no route reads or changes another
member's drafts.

**Kept drafts.** When a record leaves the replica because the member can no
longer read it on the server (reassigned, unshared, or deleted and purged),
the edits they had not pushed to it are kept as a draft of kind `kept`
(ADR 0041 §8) instead of being dropped. Its key is `["kept", object,
record]`, and its document holds only the fields the member changed and may
still read, each with the value they typed:

```json
"kept": {"reason": "access_lost", "local_record": "0190…", "values": {"notes": {"label": null, "type": "long_text", "value": "Gate code 4411"}}}
```

`local_record` is the device's own id of the record that left, which ties
the draft to that departure's conflict (absent on drafts kept before it).
It holds no start values, no record name unless the member typed one, no
owner, and none of the server's other values. Only the replica writes it;
the member reads, copies and discards it on the Drafts page. Draft writes
enter no change log, push queue, change feed or assistant operation, and a
backup copy of a local workspace is made without them.

**Edits handed back.** On a synced device, when the member may no longer
change a field they edited and had not sent (the field was made
read-only, or a role of theirs lost its write permission) but still reads
it, the replica hands the edit back as it takes the server's definitions
(ADR 0024, "Unsent edits the member may no longer make"). The record
shows the server's value of the field again, the field leaves the
record's unsent changes, and what the member typed is kept as a `kept`
draft whose key is `["kept", object, record, "not_writable"]`:

```json
"kept": {"reason": "not_writable", "values": {"custom:grade": {"label": "Grade", "type": "text", "value": "gold"}}}
```

Its document's `key` names the record, which the member still reads, so
the Drafts page offers the way to it. Edits handed back from one record
share one draft, where a field handed back again holds the later value.
The record is counted once in `returned` until the member acknowledges
the notice (the document's `kept.counted` stands until then), and the
record's other unsent changes are sent as before. Only what the member
wrote is handed back: a value an automation set on the device, or a
default the device filled in on a record it made, goes back to the
server's value with no draft. The draft expires like any other, the
workspace's expiry days after it last changed, and is counted in
`expired`; a later hand-back on the same record renews that time. Nothing of the edit is
sent afterwards, even if the member may change the field again: they make
the change again themselves. A field the member may no longer read is not
handed back: its values leave the device and the changes are counted in
`dropped`. A member who loses the right to edit a whole object or record
keeps their unsent edits queued, refused by the server at each sync
(`auth.permission_denied`); those are not handed back yet.

### The browser draft key

`GET /api/v1/me/draft-key?browser={browser id}` returns the signed-in
user's key for that browser, creating it on first use:

```json
{"browser": "6f1c…", "key": "base64url, 32 bytes"}
```

- Browser sessions only: a request with an `Authorization` header (an API
  client's or a device's token) is refused with `403 drafts.browser_only`
  before the session is looked at; no session is `401 auth.unauthenticated`.
  `browser` must be a UUID (`400 drafts.browser_invalid`).
- The response is `Cache-Control: no-store`. Keys are random, never logged
  and never audited, and never returned to another user.
- Keys are user-scoped (`draft_keys`, next to sessions): one per user and
  browser, at most 20 per user (creating a 21st deletes the least recently
  used), deleted by the worker after 90 days unused, and deleted with the
  user.
- The shell derives a per-workspace AES-256-GCM key with HKDF-SHA-256
  (salt: the workspace id; info: `limiara.record-drafts.v1`), keeps it in
  memory only as a non-extractable key, and encrypts each draft with a fresh
  96-bit nonce and associated data naming the format version, member,
  workspace and draft id. Without a key the form says "Drafts are
  unavailable" and writes nothing.

### Sign-out

`POST /auth/logout?browser={browser id}` revokes the session and, in the
same transaction, deletes that browser's draft key, so drafts left in the
browser can no longer be decrypted. The web shell's Sign out deletes the
member's drafts in the browser first, then posts. Without `browser` (or with
one that is not a UUID) sign-out revokes the session only.

## Formula fields

A field with `"field_type": "formula"` takes a `formula` and a
`formula_type` (`text`, `number`, `currency`, `percent`, `boolean`, `date`
or `date_time`; `scale` sets decimal places for numbers):

```json
{"name": "total", "label": "Total", "field_type": "formula",
 "formula": "custom:amount * (1 + custom:tax_rate / 100)", "formula_type": "currency"}
```

Its value is computed whenever a record is read and appears with the other
field values; lookups follow the reader's sharing, so a hidden target reads
as blank. Problems with the formula are `400 objects.formula_invalid` with
the position; writing a value is `records.field_read_only`. Formula fields
cannot be required, unique, indexed, searchable, tracked or defaulted.
Queries can select every formula field. A formula that reads only its own
record (no lookups, no `TODAY` or `NOW`) has a stored value, and queries
can also filter, sort and aggregate on it. Using any other formula in those
clauses is `400 query.formula_not_filterable`. `PATCH` with `formula` changes
the formula; a change that would break a formula, rule or automation using
this field is `409 objects.field_in_use`.

## Composite requests

`POST /composite` runs up to 25 record operations in one call (ADR 0023):

```json
{"all_or_none": true, "operations": [
  {"method": "create", "reference": "acme", "object": "custom:company", "values": {"name": "Acme"}},
  {"method": "create", "reference": "ada", "object": "custom:person",
   "values": {"name": "Ada", "custom:employer": "@{acme.id}"}},
  {"method": "update", "reference": "renamed", "object": "custom:person", "id": "@{ada.id}",
   "expected_version": 1, "values": {"name": "Ada L."}}]}
```

- `method` is `create`, `update`, `delete`, `undelete`, which restores a
  record from the recycle bin, or `change_owner`, which takes `owner_id`
  and transfers the record as `POST .../owner` does: an owner who is not a
  member of the workspace rejects the request with `400
  records.owner_unknown` on `operations[i].owner_id`. All but `create` take
  `id` and `expected_version`. `reference` is unique and names the
  operation.
- A whole string value of `"@{reference.id}"`, including `id`, means the
  public ID of an earlier operation's record. Using a failed or later
  operation is `composite.reference_unknown`.
- Without `all_or_none`, each operation runs on its own and a failure does
  not stop the rest. With it, they share one transaction, and the first
  failure rolls everything back: earlier operations report `409
  composite.rolled_back` and later ones `424 composite.not_run`.
- The response is `200` with `results`, one per operation in order. Each
  has `reference`, `status` and `body`: the record, or the problem the
  single-record route would return.
- Problems with the request itself are `composite.operations_invalid`
  (1 to 25 operations) and `composite.reference_invalid`.
- A create or update a device pushes for its assistant bridge carries an
  `assistant` marker, checked against the assistant policy
  ([Assistant writes on push](#assistant-writes-on-push)).

## API clients

Integrations call the routes on this page with an OAuth 2.0
client-credentials token instead of a session (ADR 0023 §3).

1. An administrator with `api_clients.manage` creates a client:
   `POST /api-clients` with `{"name": "Nightly sync"}`. The client acts as
   the administrator. To act as another member, send `"run_as"` with that
   member's id; this also needs `members.manage`. The `201` response
   includes `client_id` and `client_secret`. The secret is shown only this
   once.
2. The integration exchanges the credentials for a token:

   ```sh
   curl -u "$CLIENT_ID:$CLIENT_SECRET" -d grant_type=client_credentials \
     https://api.example.com/oauth/token
   ```

   The response is `{"access_token", "token_type": "Bearer",
   "expires_in": 3600, "workspace_id"}`. Failures use OAuth's `error` codes:
   - `401 invalid_client` for unknown or revoked clients, wrong secrets,
     and clients whose member left;
   - `400 unsupported_grant_type` or `400 invalid_request` for other
     problems.
3. It sends `Authorization: Bearer <token>` to the workspace's object
   routes and to `query`, `search`, `composite`, `bulk` and `sync`. It has exactly
   its member's access. Other routes return
   `403 auth.client_route_denied`, and an unknown or expired token returns
   `401`.

`GET /api-clients` lists clients without secrets, and
`POST /api-clients/{id}/revoke` revokes one along with its tokens. A
workspace has at most 20 active clients (`409 api_clients.limit_reached`).

## Devices

Phone and desktop apps sign a member in through the system browser and
call the routes on this page with their own tokens (ADR 0029). The
deployment lists each app's redirect URI in
`platform.devices.redirect_uris`: a private-use scheme such as
`com.example.app:/oauth`, or HTTP to a loopback address.

1. The app creates a PKCE verifier and opens the system browser at
   `GET /auth/device/login?redirect_uri=…&code_challenge=…&code_challenge_method=S256&state=…`.
   An unregistered redirect URI is `400 auth.device_redirect_invalid`, and a
   missing or plain challenge is `400 auth.device_challenge_invalid`. The
   person signs in with the identity provider, as on the web, and the
   browser returns to the redirect URI with `code` and `state`.
2. Within two minutes, the app redeems the code:

   ```sh
   curl -d grant_type=authorization_code -d code="$CODE" -d code_verifier="$VERIFIER" \
     -d redirect_uri=com.example.app:/oauth -d workspace_id="$WORKSPACE" \
     -d device_name="Ana's phone" -d platform=ios \
     https://api.example.com/oauth/token
   ```

   The response is `{"access_token", "token_type": "Bearer",
   "expires_in": 3600, "refresh_token", "workspace_id", "device_id",
   "offline_limit_seconds"}`. A code works once, for the verifier that
   started the sign-in; anything else is `400 invalid_grant`. A member has
   at most 10 active devices per workspace.
3. The access token reaches the same routes as an API client's, with the
   member's access, plus the device's own routes below.
4. Before it expires, the app sends `grant_type=refresh_token` with
   `refresh_token`. Each use returns a new refresh token, and the old one
   stops working. Presenting a used refresh token again revokes the
   device.

When a device is revoked, or its member leaves the workspace, its access
token gets `401 auth.device_wipe_required` and its refresh token
`400 invalid_grant` with `"wipe": true`. The app then deletes the
workspace's data. After `offline_limit_seconds` without reaching the
server, the app locks its data until it signs in again.

- `GET /devices` lists the caller's devices, or everyone's with
  `devices.manage`: `name`, `platform` (`ios`, `android`, `desktop`),
  `member`, `push` (the provider, never the token), `last_seen_at`,
  `revoked_at`, `revoked_by`, `revoked_reason` (`revoked`, `signed_out`,
  `refresh_reused`) and `current`.
- `POST /devices/{id}/revoke` revokes one of the caller's devices, or
  anyone's with `devices.manage`. Others' devices are `404`.
- With the device's own token only: `GET /devices/current` returns the
  device, its `member` (`id`, `display_name`, `email`, `permissions`,
  `roles` by name and `role_ids`) and the `workspace` (`id`, `name`), which
  the app builds its replica's engine from; `DELETE /devices/current` signs
  the device out, `PUT /devices/current/push` with `{"provider": "apns" |
  "fcm", "token": "…"}` sets where its push notifications go, and
  `DELETE /devices/current/push` stops them.
- `PUT /devices/current/energy` stores the device's daily battery
  summaries, once its member turned sharing on: `{"days": [...]}` with 1 to
  31 days, each `{"day": "2026-12-07", "app_version", "os_version",
  "model", "totals": {...}, "actions": [{"name", "count", "cpu_seconds",
  "written_bytes", "average_memory_bytes", "average_seconds"}]}`. A day
  sent again replaces the one before; days older than 90, or a day ahead of
  tomorrow, are refused (`devices.energy_day_invalid`), as are labels with
  other characters than a version or a model has
  (`devices.energy_label_invalid`), negative or implausible measurements
  (`devices.energy_measurement_invalid`) and more than 64 actions or one
  named twice (`devices.energy_actions_invalid`). The first days a device
  shares are audited as `devices.energy.shared`. `DELETE
  /devices/current/energy` deletes everything the device shared, which is
  audited as `devices.energy.deleted`. Only a device's own token reaches
  either.
- `GET /devices/energy?days=30` answers the days the workspace's devices
  shared over the last `days` days (1 to 90), newest day first, then by
  device, `limit` rows at a time (200 unless asked, at most 500). When
  there are more, `next` holds a cursor to pass as `after` for the next
  page (`devices.energy_cursor_invalid` for one the server did not write).
  It needs `devices.energy.read`, which the administrator role has; a
  device's token is refused. Each row's `device` has its `id` and
  `platform`, and its `name` and `member` (`id`, `name`) only for callers
  who also hold `devices.manage`. Only devices that are not revoked and
  whose member is still a member are answered. Revoking a device deletes
  what it shared, and the revocation's audit counts the days
  (`energy_days`); the worker deletes a former member's devices' days and
  every day after 90 days.

A device with a push token gets a background notification when its
workspace's change log or metadata version moves, at most once every
`platform.devices.push.quiet_seconds` (ADR 0030). It carries only
`workspace_id`: the app wakes and pulls `GET /objects/changes` as usual. A token the
provider reports invalid is forgotten, and the app registers again.

## Bulk jobs

`POST /bulk` queues up to 5,000 rows to insert, update or delete in the
background (ADR 0023 §2), and returns `202` with the job:

```json
{"object": "custom:person", "operation": "update", "rows": [
  {"id": "0a1000000000000001", "values": {"name": "Ada L."}},
  {"id": "0a1000000000000002", "expected_version": 3, "values": {"name": "Grace H."}}]}
```

- `operation` is `insert`, `update` or `delete`. Insert rows are the
  record's values. Update rows take `id`, `values` and an optional
  `expected_version`; delete rows take `id` and an optional
  `expected_version`. Without one, a row uses the record's current version.
- The caller needs create, edit or delete access to the object. Malformed
  rows reject the job with `bulk.row_invalid` against `rows[i]`, and an
  empty or oversized job is `bulk.rows_invalid`.
- The worker applies each row as its own change, with the caller's access
  as it is when the row runs, and the same validation, automations and
  evidence as the single-record routes.
- `GET /bulk/{id}` returns `status` (`queued`, `running`, `completed` or
  `aborted`), `total`, `succeeded` and `failed`. Only the submitter and
  administrators with `objects.manage` see a job.
- `GET /bulk/{id}/results?status=&after=&limit=` lists rows in order, up to
  1,000 at a time, each with `index`, `status` (`pending`, `succeeded` or
  `failed`), `record` (the public ID) and `errors` (the code the
  single-record route would return, and validation issues). Pass
  `next_after` as `after` for the next page.
- `POST /bulk/{id}/abort` stops a queued or running job; applied rows stay
  applied. A finished job is `409 bulk.job_state`.

## Automations

Administrators with `objects.manage` manage record-triggered automations
(ADR 0022) at `/objects/{object}/automations`: `GET` lists them in the order
they run, `POST` creates one, and `PATCH` / `DELETE …/automations/{name}`
change or remove one with `expected_version`.

```json
{"name": "follow_up", "trigger": "create", "timing": "after_save",
 "condition": "custom:amount >= 1000",
 "actions": [{"type": "create_record", "object": "custom:task", "values": [
   {"field": "name", "formula": "'Follow up ' & name"},
   {"field": "custom:deal", "formula": "id"},
   {"field": "custom:due", "formula": "TODAY() + 7"}]}]}
```

- `trigger` is `create`, `update` (including owner changes),
  `create_or_update`, `delete` or `undelete`. `timing` is `before_save` or
  `after_save` and cannot change. `delete` and `undelete` run after saving
  only (`automations.trigger_invalid`).
- A `before_save` automation has one `update_record` action, which sets
  fields on the record being saved before validation rules run. An
  `after_save` automation has 1 to 10 actions: `update_related` with a
  `lookup` on the record, or `create_record` with an `object`.
- `"previous": true` on an after-save `update_related` updates the record
  the lookup pointed to before the change instead (ADR 0045 E8), such as
  marking a contact's previous account relationship indirect when the
  contact moves. It acts only when the change moved the lookup to another
  record or cleared it, so never on a create. Other timings answer
  `automations.previous_not_allowed` at `actions[n].previous`: a
  background job runs on the record as it is then and has no previous
  value. Left out, it is `false`.
- `compose_text` sets a text field from two fields of related records
  (ADR 0045 E10), such as a household named after its current members:

  ```json
  {"type": "compose_text", "lookup": "custom:household",
   "field": "name", "only_while": "custom:follows",
   "related_object": "custom:member", "related_lookup": "custom:household",
   "filter": "custom:current = true", "order_by": "created_at",
   "first": "custom:contact.custom:first", "shared": "custom:contact.custom:last"}
  ```

  It reads the records of `related_object` whose `related_lookup` points
  at the record being set and that meet `filter`, in `order_by` order, at
  most 10. Records sharing the `shared` value are grouped under it in the
  order the group first appears, and lists read "Ana", "Ana & João",
  "Ana, João & Rita": "Ana & João Silva", "Ana Silva & João Costa". A
  record with neither value is left out, and the last records are dropped
  until the text fits the field. It sets the field only while the
  checkbox `only_while` is on, and leaves it as it is when no record has a
  value. The record being set is the one `lookup` points to after saving
  (with `previous`, as on `update_related`), or, without `lookup`, the
  record itself before saving or in the background; after saving that is
  `automations.actions_invalid`. `field` is `name` or a text field;
  `filter` is one condition of the query language, `order_by` a standard
  or indexed field, and `first` and `shared` text fields that may follow
  lookups. It reads the related records as the system, whatever the
  member who saved may see, so it needs `objects.manage`, and it is
  checked when saved against the fields its author reads. Problems
  include `automations.compose_invalid`.
- Each value is a formula evaluated on the saved record, in the language of
  validation rules, including `ISNEW`, `ISCHANGED` and `PRIORVALUE`. It is
  type-checked against the field it sets. `condition` is an optional
  boolean formula, and empty text clears it.
- Problems name their place, such as `actions[0].values[1].formula`, with
  codes `automations.formula_invalid`, `automations.condition_invalid`,
  `automations.field_invalid`, `automations.lookup_invalid`,
  `automations.object_unknown`, `automations.actions_invalid`,
  `automations.compose_invalid`,
  `automations.value_required` and `automations.limit_reached`, plus
  `409 automations.duplicate_name`.
- Automations run in system context in the save transaction. When one
  fails, the member's save fails with `400 validation.failed` and an error
  with `field: "record"` and `code: records.automation_failed` that names
  the automation and the reason. Automations stop at 5 levels deep and
  100 saves per change.
- Deleting a field an active automation needs fails with
  `409 objects.field_in_use`.
- Records that after-save actions save carry `automation_id` in their
  events and audit entries.
- `timing: "async"` runs the actions in the background shortly after the
  change. `timing: "scheduled"` runs them at a time set by
  `"schedule": {"offset_minutes": 60, "from": "custom:due"}`, where `from`
  is a date or date-time field or is left out for the time of the change.
  Both can also use `update_record` on the record they ran for. A job is
  queued with the change and run by the worker as the member who made it.
  Failed attempts are retried with backoff, up to 5. Problems include
  `automations.schedule_invalid`.
- Every action can have a `when` formula: it runs only when that holds,
  so an automation can branch. `{"type": "publish_event", "event":
  "order_placed", "values": [{"field": "total", "formula": "custom:total"}]}`
  publishes a `platform.objects.workspace-event.v1` event through the
  outbox, carrying the event name, object, record, automation and fields.
  It is not allowed before saving. Problems include
  `automations.event_invalid`, and `automations.field_not_publishable`
  for a value whose formula reads an address field, directly or through a
  formula field: events carry ids and field names, never an address.
- `GET …/automations/{name}/jobs?limit=` lists the automation's jobs,
  newest first: `status` (`pending`, `running`, `succeeded`, `failed` or
  `cancelled`), `due_at`, `attempts` and `last_error`.
  `POST …/jobs/{id}/retry` retries a failed job, and `POST …/jobs/{id}/cancel`
  cancels a pending one. Any other state is `409 automations.job_state`.
- `GET …/automations/{name}/runs?limit=&cursor=` lists the automation's
  runs from the last 30 days, newest first, with `next_cursor`. Each run has
  the record, `event`, `outcome` (`succeeded` or `failed`, with `detail`),
  `saves`, `ran_at` and `ran_by`. A failed run's change was rolled back.

## Search

`GET /search?q=…` searches every searchable object the caller can read
(ADR 0020). Each query term matches the start of a word in a record's name
or in a field marked searchable; every term must match. Results are grouped
by object, best group first:

```json
{"data": [{"object": "custom:account", "label": "Account", "plural_label": "Accounts",
  "records": [{"id": "0a1000000000000001", "name": "Acme Industries", "fields": {"custom:email": "sales@acme.example"}}],
  "has_more": false}]}
```

- Names count more than fields, exact words more than prefixes; ties sort
  by name.
- Sharing applies per object, and records in the recycle bin are never
  returned. `fields` holds up to three searchable field values.
- `limit` sets the records per object (default 5, at most 50). `object`
  searches one object only, with up to 200 records, for a results page.
- Queries need at least two letters or digits (`400 search.too_short`) and
  at most 200 characters (`search.too_long`); other codes are
  `search.limit_invalid` and `search.object_unknown`.
- The index is updated in the same transaction as each record change, so a
  saved record is found at once.

## History

Objects with `track_history` keep each record's lifecycle, name and owner
changes; fields with `track_history` also keep their old and new values
(ADR 0017). `GET /objects/{api_name}/records/{id}/history` returns entries
newest first with `kind` (`created`, `changed`, `deleted`, `undeleted`,
`archived`, `unarchived`, or `updated` for a change recorded without its
fields, as history migrated from Contacts' timeline is),
`field`, `old_value`, `new_value`, `changed_at` and `changed_by`; owner
changes also carry `old_user` and `new_user`. `related` names lookup values
the caller can see, and `cursor` and `limit` (1 to 200) page through older
entries. History follows record visibility, includes records in the recycle
bin and hides retired fields. Set the flags with `PATCH /objects/{api_name}`
and `PATCH /objects/{api_name}/fields/{field}`.

Each entry also has `source`: what the change came through (#233, ADR 0017
"Change source"), as `{"kind": "...", "detail": "..."}`, or `null` for
entries written before sources were recorded. `kind` is one of `web` (a
browser session), `api_client` (an API client's token; `detail` is the
client's id), `device` (a synced device's token or its replica; `detail` is
the device id when known), `automation` (`detail` is its API name),
`quick_action` (its API name), `assistant` (a device assistant such as
`siri`), `import` (a bulk job; `detail` is the job id) or `system`.
`detail` is omitted when there is none. The server sets the source from
what authenticated the request; no header or body field sets it, and it
never changes what the caller may do. Audit entries carry the same
`source` in their metadata; outbox events carry only `source` as the kind,
without the detail.

## Activity

Every record keeps one activity entry per write, whatever its object and
fields track (ADR 0017, "Record activity").
`GET /objects/{api_name}/records/{id}/activity` returns them newest version
first with `kind` (`created`, `updated`, `archived`, `unarchived`,
`deleted` or `undeleted`), `version` (the record's version after the
write), `changed_at`, `changed_by` and `source`, as history has them.
Entries name no field and hold no value, so a caller who can see the
record sees all of its activity. `cursor` and `limit` (1 to 200) page
through older entries. Activity follows record visibility and includes
records in the recycle bin; writes made before activity was recorded have
none.

## Sharing and ownership

Record access follows ADR 0016. Object permissions set the ceiling; within
it a caller sees a record when they hold view all or modify all, own it,
manage its owner through the reporting line (when the object's
`grant_hierarchy` is on), the object's `sharing_model` is `read` or
`read_write`, or the record is shared with them or one of their roles. A
record the caller cannot see is `404` everywhere: reads, edits, lists,
lookups and `related` names.

A single-record read carries `access`: `read`, `edit`, `delete`, `share`
and `transfer` for the caller, so clients offer only the actions that will
succeed.

| Method and path | Purpose |
| --- | --- |
| `GET /objects/{api_name}/records/{id}/sharing` | Owner, the caller's rights and the manual shares with grantee names; needs the right to share |
| `PUT /objects/{api_name}/records/{id}/sharing/{user\|role}/{grantee_id}` | Grant or change `{"access": "read" \| "edit"}` |
| `DELETE /objects/{api_name}/records/{id}/sharing/{user\|role}/{grantee_id}` | Revoke a share |
| `POST /objects/{api_name}/records/{id}/owner` | Transfer with `{"owner_id", "expected_version"}`; removes manual shares |
| `POST /objects/{api_name}/records/{id}/device-contacts-exports` | Add to Contacts (ADR 0052 §4): the member saved this record's person to the phone's Contacts, as `{"id", "exported_at"}` (both optional: the save's own id, new when left out, and the device's time, now when left out). Audited as `records.record.exported_to_device_contacts` on `record:<id>`, naming the object, the record, `export_id`, `exported_at`, the device's time as `exported_at_claimed` and the server's as `received_at`, and never a value; no event. The same `id` from the same member is recorded once, so a device that lost the answer can send it again. `403 device_exports.off` while the workspace does not allow Add to Contacts, except a save the device says it made before the settings last changed, which is recorded and flagged `setting_off`. A time older than 90 days (the longest offline lease) is `400 device_exports.time_invalid`; one more than a day ahead is recorded at the server's time and flagged `clock_ahead`. A member is limited to 300 saves an hour: past it, `429 device_exports.rate_limited`. Recorded for a record the member has lost access to since, as the save already happened. A record or object that does not exist is answered alike, `204`, with nothing recorded, so the answer never tells a member which records they cannot read exist. `204` once kept. A synced device's bridge keeps it, whatever the record's state now, and sends it after the records are pushed, once the server has the record it names; it forgets one the server answers `400`, `404` or `422`, and keeps the rest for the next sync on any other refusal, without holding back the sync. A local workspace records it at once, under the same rules |
| `GET /users` | Workspace members with `manager_id`, plus `can_manage` |
| `PUT /users/{id}/manager` | Set or clear `{"manager_id"}`; needs `members.manage`; cycles return `409 members.reporting_cycle` |
| `GET /roles` | Workspace role names, for role shares |

Owners, their managers and modify-all holders share; an `edit` share never
grants delete or the right to share further. Transferring needs edit access plus ownership,
modify all or `records.transfer`. Unknown grantees return `400
records.grantee_unknown`, unknown new owners `400 records.owner_unknown`,
and sharing with the owner `400 records.share_owner`. Shares and transfers
emit `platform.objects.record-sharing-changed.v1` and
`platform.objects.record-owner-changed.v1`.

## Reports

Saved reports (ADR 0027) are record queries with a name and a way to show
their rows. A report runs as whoever opens it, so a shared report shows
each member only the records they can see.

| Method and path | Purpose |
| --- | --- |
| `GET /reports` | The reports the caller sees, and `can_manage` |
| `POST /reports` | Save a report |
| `GET /reports/{id}` | The report and its rows, run as the caller (`cursor`, `page_size`) |
| `PATCH /reports/{id}` | Change only the values sent; send `expected_version` |
| `DELETE /reports/{id}?expected_version=` | Delete a report |

A report has a `name` (1 to 80 characters), an optional `description`, a
`query` in the query language, a `chart` and a `visibility`:
- `chart` is `table` (the default), `bar`, `line`, `pie` or `metric`;
- charts take a `value_column`, a number, currency or percent column of the
  query; bar, line and pie charts also take a `label_column`;
- `visibility` is `private` (its owner, the default) or `workspace` (every
  member).

Saving checks that the query runs for the caller, and reports its problems
under `query` with the query language's codes. A chart column that is not
in the query fails with `reports.value_column_invalid` or
`reports.label_column_invalid`. Sharing a report with the workspace, and
changing or deleting someone else's report, needs `reports.manage`; a
private report of someone else is missing. A workspace keeps at most 1,000
reports (`409 reports.limit_reached`); concurrent saves are serialised, so
they cannot exceed it.

Each report carries `can_edit`: whether the caller may change or delete
it (its owner, or a member with `reports.manage`), and `owner_plugin`: the
plugin that provides it, or `null` (ADR 0037 §5). A plugin's reports are
shared with the workspace and owned by the member who enabled the plugin.
Changing one keeps it as the workspace made it through the plugin's
upgrades; deleting one means the plugin never adds it again. While the
plugin is not enabled, its reports are missing from the list and from
`GET /reports/{id}`. The run result is under
`result`, in the shape of `GET /query`; pass its `next_cursor` back as
`cursor` for the next page of rows.

## Navigation

Objects marked `in_navigation` that the caller can read are added to the
workspace's UI contributions (`GET /ui/contributions`) as
`objects.{api_name}` entries routed to `/o/{api_name}`, after feature
navigation. The contribution `revision` changes when object navigation or
the caller's engine permissions change, so the shell refreshes without a
reload. When the engine cannot be read, or on the server which pages People
and Organisations open, the whole answer is that refusal, as
on the routes below: `503`, or on a device `409 storage.workspace_locked`
and `409 sync.lease_expired`; never an empty list, which would read as
access taken away. The engine permissions the caller holds (`objects.manage`,
`records.view_all`, `records.modify_all`, `reports.manage`) are listed with
the feature permissions. A `reports` entry routed to `/reports`
follows the objects.

## Dashboard cards

The apps in the UI contributions carry `cards`: the dashboard cards of
their Today home that the caller may use (ADR 0041 §5), each with its
`id` (`<plugin id>:<name>`), `label`, `description`, `presentation`
(`list`, `count`, `next` or `report`) and `route` (`null` when the caller
cannot open the card's target).

`GET /api/v1/workspaces/{id}/dashboard-cards/{card id}` answers one card as
the caller, through the query path, so sharing and field-level security
apply: `records` for `list` (at most 10), `count` for `count`, `record`
(or `null`) for `next`, with the record's first readable address, and
`report`, `columns` and `rows` for `report`. A card that does not exist,
one of a plugin that is not enabled, and one the caller may not use are all
`404 resource.unavailable`. The route needs a signed-in member, like the UI
contributions; API clients are refused. See
[Dashboard cards](../plugins/objects.md#dashboard-cards) for how plugins
declare them and the shapes of the answers.

### Workspace cards

Members who hold `reports.manage` may add saved reports to an app's Today,
after the cards its plugin declares (ADR 0041 §5):

- `POST /api/v1/workspaces/{id}/apps/{app id}/cards` with
  `{"report_id": "<uuid>"}` adds the report at the end and answers `201`
  with `{"id", "app", "report_id", "position", "added_at", "added_by"}`.
  The app id is `<plugin id>:<name>` of an app a plugin of the workspace
  declares; any other is `404 resource.unavailable`, as is a report the
  caller does not see. Only a report shared with the workspace can be
  added: a private one is `400 validation.failed` with
  `apps.card_report_private` on `report_id`. A report already on the app is
  `409 apps.card_exists`, and an app holds at most 10 such cards
  (`409 apps.cards_limit_reached`).
- `DELETE /api/v1/workspaces/{id}/apps/{app id}/cards/{report id}` takes it
  off and answers `204`; the report is kept. One that is not there is
  `404 resource.unavailable`.

Without `reports.manage` both are `403`. Neither is served on a device, and
API clients are refused, as for the cards themselves.

In the UI contributions an added report appears among the app's `cards`
with `"workspace": true`, the id `@report:<report id>`, the report's name as
its label, the `report` presentation and the report's page as its route,
and is answered by `GET .../dashboard-cards/@report:<report id>` like a
plugin's report card. Each member is offered it only while the report is
shared with the workspace and its query plans for them, field-level
security included; its rows are run as them. A report made private again
leaves every Today, its owner's included, until it is shared again, and a
deleted report leaves every app. A report the plugin's own cards already
show is not shown twice.

### Today's arrangement

Each member arranges an app's Today for themselves, and the arrangement is
kept in the workspace rather than in the browser
([ADR 0048](../adr/0048-dashboards.md) §5):

- `GET /api/v1/workspaces/{id}/apps/{app id}/layout` answers
  `{"app", "arranged", "widgets", "hidden", "updated_at"}`: `widgets` lists
  `{"id", "size"}` in order, with `size` one of `small`, `medium` and
  `large`, and `hidden` the widgets the member took off. `arranged` is
  `false`, with empty lists, when the member has not arranged the app and
  sees the app's own order.
- `PUT` on the same path with `{"widgets": [...], "hidden": [...]}` replaces
  the caller's arrangement and answers it. A widget id that is empty, longer
  than 200 characters, holds control characters or appears twice, or more
  than 30 widgets in either list, is `400 validation.failed` with
  `dashboards.layout_invalid`. Widget ids are not checked against the
  app's cards, so an arrangement outlives a card that comes and goes.
- `DELETE` on the same path forgets the arrangement, bringing back the
  app's own, and answers `204`.

The app id is `<plugin id>:<name>` of an app a plugin of the workspace
declares; any other is `404 resource.unavailable`. Every member may arrange
their own Today and only their own: the member is always the caller.
Taking a widget off hides it for that member and deletes nothing. API
clients are refused. A local workspace on a device serves all three; a
synced device answers `403 sync.server_only`, and the web app then keeps
the arrangement in the browser.

### Your own widgets

Each member may make widgets of their own on an app's Today, which only
they see ([ADR 0048](../adr/0048-dashboards.md) §3 to §5). A widget is a
record query and a way to show it, and keeps no results:

- `GET /api/v1/workspaces/{id}/apps/{app id}/widgets` answers
  `{"widgets": [...]}`, the caller's own on that app, oldest first, each
  `{"id", "app_id", "kind", "label", "query", "fields", "compare",
  "created_at", "updated_at"}`.
- `POST` on the same path with `{"kind", "label", "query", "fields",
  "compare"}` makes one and answers `201` with it. `kind` is `count`,
  `list` or `next`, as a plugin's cards; `label` is 1 to 80 characters;
  `query` is a record query of at most 4,000 characters: `SELECT COUNT()`
  without `GROUP BY` for a count, records for a list or next. `fields`, for
  a list or next only, names up to three fields the query selects, shown
  beside each record's name. `compare`, for a count only, is `{"query",
  "label"}`: a second count over the same object and a label of 1 to 40
  characters.
- `PUT .../widgets/{widget id}` with the same body replaces one, keeping
  its id, and answers it; `DELETE` on the same path deletes it and answers
  `204`.

A body of the wrong shape is `400 validation.failed` with
`dashboards.widget_invalid`. A widget is kept only when its query plans for
the caller, as a card's would: an object or field they cannot read, or a
query its kind cannot show, is `400 validation.failed` with
`dashboards.widget_unusable`. More than 30 widgets on one app is `409
dashboards.widgets_limit_reached`. A widget that is not the caller's, or
not on that app, is `404 resource.unavailable`, as is an app no plugin of
the workspace declares.

A widget joins the app's cards in the UI contributions, after the plugin's
and the workspace's, with `"personal": true` and the id `@widget:<id>`,
and is answered by `GET .../dashboard-cards/@widget:<id>` like any card,
planned and run as the caller every time: sharing and field-level
security apply. One whose query no longer plans for the caller is still
listed, with `"available": false` and no route, so they can delete it, and
answering it is `404`. A local workspace on a device serves all four
routes; a synced device answers `403 sync.server_only`.

## Appearance

`GET /api/v1/workspaces/{workspace_id}/me/appearance` returns the theme and
the mode the calling member chose in the workspace, and `PUT` on the same
path with `{"theme": "platform.themes:tuga", "mode": "dark"}` keeps a new
choice ([ADR 0047](../adr/0047-themes.md) §8). The web shell saves a
member's choice from Settings → Appearance here as well as in the browser,
so another browser follows it until the member chooses there.

```json
{"chosen": true, "theme": "platform.themes:tuga", "mode": "dark"}
```

- `theme` is a theme id, `original` or `<plugin>:<name>`, or `null` for the
  workspace's default. `mode` is `system` (the device's setting), `light`
  or `dark`. Until the member chooses, the answer is `chosen` false with
  `theme` null and `mode` `system`.
- The member is the caller, taken from the session: the request names no
  member, so one member never reads or changes another's choice. Choosing
  needs no permission.
- A theme need not be offered now. The choice is kept when its plugin is
  disabled, and the shell shows the workspace's default until the theme
  comes back.
- Anything else returns `400 appearance.invalid` and keeps nothing: a
  malformed theme id, another mode, a missing or unknown field. `theme`
  must be given, as `null` for the workspace's default.
- Someone who is not a member gets the workspace's usual
  `404 workspace.not_found`.
- Answers carry `Cache-Control: no-store`.
- Browser sessions and a device's own token reach the route; API clients
  are refused with `403 auth.client_route_denied`. A synced device sends a
  choice made on it with its next sync, then takes the workspace's copy,
  and its bridge answers the route from its replica (below). A local
  workspace on a device serves no such route: its choice stays on the
  device.
- The choice is kept in `member_appearance`, one row per member, keyed by
  `tenant_id` and the member under forced row-level security, and goes when
  the membership does. It is a preference, not evidence: it writes no audit
  record and no event.

## Errors

Errors use the problem format with a stable `code`. Validation failures
return `400 validation.failed` with an `errors` list of `{field, code,
detail}`. Version mismatches return `409 records.version_conflict`.
Changing a field the caller reads but may not change returns
`403 records.field_not_writable`, with the fields in `errors`.
A pushed assistant write the workspace's assistant policy does not allow
returns `403 assistant.not_allowed`, and an assistant marker on anything but
a device's push `400 assistant.marker_not_accepted` (see
[Assistant policy](#assistant-policy)).
Changing or deleting what a plugin owns returns `409 objects.plugin_owned`;
the codes for refused plugin installations are listed in
[Declaring objects](../plugins/objects.md#enabling-upgrading-and-disabling).
On a device, a synced workspace refuses changes the server makes with
`403 sync.server_only`, and a local workspace refuses what it does not serve
with `403 local.unavailable` (see [Local workspaces on a
device](device.md#local-workspaces-on-a-device)).

## On a device

What the app on a device adds to this API (the routes a local workspace
serves, address lookup, Contacts and speech) is on its own page, the
[Device API](device.md).

## Events and audit

Every mutation writes an audit record and a `platform.objects.*.v1` event in
the same transaction: object, field and object-permission changes, record
created, updated, deleted, undeleted, archived and unarchived
(`record-archived`, `record-unarchived`, with the record payload), records
purged from the recycle bin (`record-purged`, one per record, with one
`records.recycle_bin.purged` audit entry per purge transaction rather than
one per record, or `records.recycle_bin.deleted_for_good` where a member did
it, with the member and the records' ids, never their names), and reports created, updated and
deleted (`report-created`, `report-updated`, `report-deleted`, naming the
report, chart and visibility but not the query), reports added to and
taken off an app's Today (`platform.objects.app-card-added.v1`,
`-removed.v1`, audited as `apps.card.added` and `apps.card.removed` on
`app:<app id>`, naming the app, the report id and its position, never the
report's name or query), Today arrangements saved and reset
(`platform.objects.dashboard-layout-saved.v1`, `-reset.v1`, audited as
`apps.layout.saved` and `apps.layout.reset` on `app:<app id>`, naming the
app and, when saved, how many widgets are shown and hidden), members' own
widgets made, changed and deleted (`platform.objects.personal-widget-created.v1`,
`-updated.v1`, `-deleted.v1`, audited as `apps.widget.created`,
`apps.widget.updated` and `apps.widget.deleted` on `app:<app id>`, naming
the app, the widget's id and its kind, never its name or query), the record draft expiry
(`platform.objects.draft-settings-updated.v1`, naming the old and new number
of days), the workspace settings
(`platform.objects.workspace-settings-updated.v1`, naming the old and new
time zone, default theme and address lookup), and quick actions created,
updated and deleted (`platform.objects.quick-action-created.v1`,
`-updated.v1`, `-deleted.v1`, naming the object, the action, its kind and
target, its fields and the fields it presets, never the preset values), and
assistant policy changes (`platform.objects.assistant-policy-updated.v1`). Payloads name the object, record and
changed fields, never field values; lookup and related-to values, which
are record ids, are no exception. Changes a plugin's installation makes
also carry `"plugin": "<plugin id>"`, with the member who changed the
plugin's state as actor; suspending and resuming a plugin's objects are
`object-updated` events with `"suspended"`, audited as
`objects.object.suspended` and `objects.object.resumed`. A related action the
engine skips leaves only an audit record, `objects.quick_action.skipped`,
naming the object, the action, the plugin and the reason; nothing changed,
so no event is published.
