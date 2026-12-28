# Declaring objects

**Status:** experimental. Design: [ADR 0033 §2](../adr/0033-activities.md),
naming in [ADR 0015 §3](../adr/0015-metadata-driven-objects.md).

A plugin can ship engine objects: definitions the object engine stores and
serves like the objects a workspace administrator creates, with records,
sharing, permissions, validation rules, automations, quick actions, search,
reports and device sync. When a workspace enables the plugin, the kernel
creates or migrates the objects there. The fixture `fixtures/plugins/tracker`
declares a Milestone and a Ticket that looks one up, and the first-party
plugin `plugins/activities` declares Task and Event with a Log a call
related action ([Activities](../product/activities.md)). The fixture
`fixtures/plugins/deliveries` declares what a device does with a member's
records: the ones it keeps, reminders, arrival prompts, activities in
progress, maps and calls.

## Declaring objects and fields

Declare each object under `[[objects]]` and its fields under
`[[objects.fields]]`:

```toml
[[objects]]
name = "milestone"
label = "Milestone"
plural_label = "Milestones"
name_label = "Milestone name"
key_prefix = "tkm"

[[objects]]
name = "ticket"
label = "Ticket"
plural_label = "Tickets"
key_prefix = "tkt"
track_history = true

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
required = true
options = [
  { value = "open", label = "Open", default = true },
  { value = "done", label = "Done" },
]

[[objects.fields]]
name = "milestone"
label = "Milestone"
field_type = "lookup"
reference_object = "example.tracker:milestone"
```

API names are `<plugin id>:<name>`: the tracker's objects are
`example.tracker:milestone` and `example.tracker:ticket`, and their fields
`example.tracker:status` and so on. The plugin id must work as a namespace:
dotted tokens of lowercase letters, digits and underscores, each starting
with a letter (`example.tracker`, not `example.my-tracker`).

| Object setting | Rule |
| --- | --- |
| `name` | A lowercase letter, then lowercase letters, digits or single underscores, up to 63 characters; unique in the manifest. |
| `label`, `plural_label`, `name_label` | 1 to 80 printable characters. `name_label` labels the standard name field and defaults to "Name". |
| `description` | Up to 1000 characters. |
| `key_prefix` | Three characters: a lowercase letter, then lowercase letters or digits. Unique in the manifest and in the workspace; fixed once installed, because every record id starts with it. |
| `sharing_model` | `private`, `read` or `read_write` (the default). Only the starting value: the workspace owns it afterwards. |
| `searchable`, `in_navigation` | Default `true`. |
| `track_history` | Default `false`. |
| `name_from` | Optional. `{ fields = ["first_name", "last_name"], separator = " " }`: two or three distinct short names of the object's own `text` fields without a `read_permission`, and a separator of at most five printable characters (a space by default). The engine then composes every record's name from them and refuses writes to the name (ADR 0035 G17). An upgrade that changes it renames the object's records. |
| `name_auto` | Optional, and not with `name_from`. `{ prefix = "PC-", digits = 6 }`: a prefix of at most 10 printable characters (without `~` or leading spaces; may be left out) and 1 to 10 digits. The engine then names each new record with the prefix and the object's next number, padded with zeros, and refuses writes to the name (ADR 0045 E4). An upgrade that changes it applies to records made afterwards. |
| `dormant` | Optional, default `false`. A dormant object is installed out of service and stays out of service when the plugin is enabled, until the plugin wakes it (see below; ADR 0035 G11). |
| `resource` | Optional. The record resource the object serves, in the plugin's own namespace, such as `example.crm.person`: other plugins' `[[extensions.fields]]` for that resource become fields of this object (see [Fields other plugins add](#fields-other-plugins-add)). At most one object per resource. Once set, an upgrade cannot change it (`409 plugin.objects_resource_changed`). |
| `path_field` | Optional. The short name of one of the object's single-value picklists: the record page shows it as a path and the board groups by it (ADR 0037 §2). Upgrades keep it in line with the manifest. |

| Field setting | Rule |
| --- | --- |
| `name`, `label`, `description` | As for objects; names unique per object. |
| `field_type` | `text`, `long_text`, `email`, `phone`, `url`, `number`, `currency`, `percent`, `boolean`, `date`, `date_time`, `picklist`, `multi_picklist`, `lookup`, `related_to`, `text_list` (free-form tags, ADR 0035 G7) or `address` (a postal address with optional coordinates, ADR 0041; searchable, never unique, never a preset). Formula, master-detail and roll-up summary fields cannot be declared yet. |
| `required`, `indexed`, `track_history` | As for workspace fields. |
| `unique` | Text, email, phone, URL and number fields only. |
| `searchable` | Text-like fields only. |
| `max_length` | Text (1 to 255), long text (1 to 131072) and email (1 to 320; 255 when left out) only. |
| `scale` | Number, currency and percent only; 0 to 8. |
| `options` | Required for picklists and only allowed there: up to 200, each with `value`, `label` and optional `default`, `outcome` and `weight`. `outcome` is `open` (the default), `positive` or `negative`, and only a single-value picklist's options may close a record (ADR 0037 §1). `weight` is a percentage from 0 to 100. |
| `reference_object` | A lookup's target. |
| `reference_objects` | A related-to field's starting allowlist: 0 to 10 distinct targets. Workspace administrators choose the rest (see below). |
| `delete_behaviour` | A lookup's: `clear` (the default) or `restrict`. |
| `hierarchy` | Optional, `false` by default. `true` on a lookup to its own object, such as a parent account, makes it a hierarchy: writes that would make a cycle or a chain deeper than ten levels are refused ([Hierarchy lookups](../api/objects.md#hierarchy-lookups), ADR 0045 E3). Fixed once installed. |
| `shown_for` | Optional. `{ field = "kind", values = ["business"] }` names a picklist declared earlier in the same object and some of its values: forms and record pages show the field only for those values, and a required field is required only then ([Fields shown for some values](../api/objects.md#fields-shown-for-some-values), ADR 0045 E5). Presentation only; it hides nothing from the API. An upgrade may change or remove it. |
| `extensible` | Optional, picklists only. `true` lets workspaces add their own values after the plugin's, and deactivate the plugin's ([Workspace values on a plugin's picklist](../api/objects.md#workspace-values-on-a-plugins-picklist), ADR 0045 E7). The workspace's values start with `custom:`, which a manifest's option values may not, on any picklist. Upgrades keep the workspace's values and its deactivations. An upgrade may turn it on or off. |
| `read_permission`, `write_permission` | Optional. A permission the plugin declares in `[[permissions]]` that a member needs to read the field, and on top of that to change it ([Field permissions](../api/objects.md#field-permissions)). Upgrades apply the manifest's; workspace administrators cannot change them. |
| `data_classification`, `purpose`, `retention_days`, `encrypted` | Optional governance declarations ([Field governance](../api/objects.md#field-governance)): `data_classification` is `public`, `internal`, `personal` or `sensitive`; a classified field that is not public states a `purpose` (1 to 4,000 characters), a sensitive one sets `encrypted = true`, and `retention_days` is positive. Upgrades apply the manifest's; workspace administrators cannot change them. |

A target is an API name: one of the plugin's own objects, or an object of a
plugin the manifest declares a dependency on (or, in a related-to
allowlist, an optional dependency: see below). A plugin cannot point at
`custom` objects, which exist only in some workspaces, and cannot declare
anything in the `custom` namespace. A manifest declares at most 20 objects
and 100 fields per object. The manifest is refused when it is read if any
rule is broken (`ManifestError::InvalidObject` or `InvalidObjectField`),
and unknown keys are refused rather than ignored.

## Device pins

An object may declare a device pin: the records a synced device always
keeps, so a member's day works with no network ([ADR 0041
§8](../adr/0041-field-service.md#8-my-day-on-the-phone)). Field Service's
Visit pins the member's visits from yesterday to a week ahead, with their
jobs and checklist items:

```toml
[objects.device_pin]
filter = "owner = $me AND platform.fieldservice:scheduled_start >= YESTERDAY AND platform.fieldservice:scheduled_start <= NEXT_N_DAYS:7"
cap = 500
lookups = ["job"]
children = [{ object = "checklist_item", field = "visit" }]
```

| Key | Meaning |
| --- | --- |
| `filter` | A query condition (ADR 0019) on the object's own and standard fields, run as the member. Its top-level `AND` conditions must bound an indexed date or date-and-time field from below and above. |
| `cap` | The most records the pin keeps per member, 1 to 2,000; 500 when left out. Lookups and children are capped the same way. |
| `lookups` | The object's lookup fields whose records the pin keeps too. |
| `children` | Records of the plugin's objects that point at a pinned record through the named lookup field. |

Installing refuses an unbounded filter (`plugin.device_pin_unbounded`), a
cap out of range (`plugin.device_pin_cap_invalid`), and a filter that
follows a lookup, uses a subquery or names another object's fields
(`plugin.device_pin_invalid`). A pin decides only where a record is kept,
never whether it is there: the member's access, the offline lease, a wipe
and revocations apply as to any record. Until tiered storage exists, a pin
makes a sync fetch, in full, any pinned record the device lacks: after new
definitions, after a reconnect, and otherwise at most every fifteen
minutes.

The bound is checked by shape only: top-level `AND` conditions comparing
the field with dates. A bound under `NOT` or `OR`, or compared with
`NULL`, does not count, and a bound years ahead passes, so the cap is what
limits what a pin keeps. Children are kept in the pin's order of their
parents: when the cap cuts them off, the earliest records keep all theirs.

### Offline changes and automations

A synced device runs an object's before-save automations that are safe to
run twice: those whose values read no field that any of them sets, and
whose condition and `when` read no field that another of them sets. The
server runs every before-save automation again on push. Guard a timestamp
in the condition, `ISBLANK(finished_at)`, and set it with `NOW()`, or set
it with `IF(ISBLANK(finished_at), NOW(), finished_at)`: the device's time
is then kept and recorded as asserted by the device. Only that exact
shape of a self-reading value runs on the device; any other value that
reads a field an automation sets stays on the server. An
automation that reads a field hidden from a member is not sent to their
device.

A record's offline changes reach the server one step at a time: changes
merge into one update until one writes again a step field (the object's
path field, or a field its update quick actions preset) that an earlier one
in the update wrote, which starts the next. A status changed three times
offline arrives as three updates, in order, and after-save automations and
history see each; repeated edits to other fields still merge. An office
edit to other fields in the meantime does not stop the steps. When a step
cannot go whole, such as one the server refuses for a rule added since, the
record's remaining changes go as one update with its current values, so
nothing the member did is lost and their later fix takes effect. A record
made offline goes as one create with its final values. A field the member
may not write is never pushed, so a time an automation sets in it offline
is set again by the server at push.

## Related-to fields the workspace points

A plugin rarely knows which objects a workspace has. Its related-to field
may therefore start with an empty or partial allowlist, and the workspace's
administrators change it with the field API's `PATCH ... reference_objects`
(up to 10 objects, any active object, the list may be emptied). This is the
one property of a plugin's field administrators may change; anything else
in the same request is refused with `objects.plugin_owned`. The manifest's
list is only the starting value: an upgrade never changes an installed
field's allowlist, as with `sharing_model`.

### Objects of optional dependencies

A plugin that works on its own but fits with another may declare it as an
optional dependency (ADR 0035 G18):

```toml
[optional_dependencies."platform.sales"]
version = ">=0.1.0"
reasons = ["composition"]
description = "Leads and opportunities in Related to and Who"
```

It takes the same keys as `[dependencies]`, but the plugin installs and
enables without it, and it grants nothing. It may not name the plugin
itself or one of its dependencies. Its only effect is that a related-to
field's `reference_objects` may name that plugin's objects; a lookup may
not, since it has one target and would not work without it.

Such an entry is not part of the field at install. It waits until the
named object is active in the workspace, at install if the other plugin is
already enabled, or when that plugin is enabled later, and then joins the
allowlist through an ordinary field change, so the field's related actions
are offered to it as to any object entering the allowlist. Each entry
joins once per field: an administrator who removes it keeps it removed
through re-enabling and upgrades of either plugin. An allowlist that is
already full leaves the entry waiting until there is room: it joins as soon
as an administrator's change to that allowlist makes some.

While the allowlist is empty, the field holds no new values: writes answer
`records.reference_object_not_allowed`, the candidates route refuses every
object, and device replicas keep the field with nothing allowed. Changing
the allowlist runs the usual cascades: values pointing at an object taken
out are kept, and create quick actions that fill the field from that object
are deleted (ADR 0032 §4).

## Fields other plugins add

A plugin adds simple fields to another plugin's records with ADR 0012
`[[extensions.fields]]`, naming the host plugin, the host's resource and a
key. When the host serves that resource with an engine object (its
`resource`), each declaration becomes a field of that object (ADR 0035 G6):

- **Name and owner.** The field is `<extending plugin>:<key>`, such as
  `example.loyalty:tier`, with origin `plugin`. It belongs to the
  extending plugin: its upgrades change it, and neither the host's
  installation nor workspace administrators may (`409 objects.plugin_owned`).
- **Types.** `text` stays text up to 255 characters and becomes long text
  above that, keeping its `max_length`; `number` becomes a number with
  up to 8 decimal places, the engine's widest scale; `boolean` and `date`
  keep their type; `choice` becomes a picklist with the same options.
- **Permissions.** The declaration's `read_permission` and
  `write_permission`, which the extending plugin declares, become the
  field's [field permissions](../api/objects.md#field-permissions).
- **Lifecycle.** The fields follow the extending plugin, not the host. They
  are installed out of service and come into service when it is enabled.
  While it is disabled or removed they are out of service: left out of
  definitions, records, queries, search and replicas, refusing values. Records
  keep their values, unseen, even when edited meanwhile, and show them again
  when the plugin is enabled. An upgrade changes them without bringing them
  back into service.
- **Order.** Each workspace keeps the extending plugin's declarations, so
  a host object installed later, or given a `resource` by an upgrade, gets
  the fields then.

The `classification` of a declaration is not carried over yet: an
engine field that is not public needs a purpose (G9), which ADR 0012
declarations do not have. Retiring the fields of a removed plugin after the
ADR 0012 retention window is a follow-up; until then they stay out of
service with their values.

## Related actions

An object may declare create quick actions ([ADR 0032](../adr/0032-quick-actions.md))
for the objects its related-to fields allow:

```toml
[[objects.related_actions]]
field = "related_to"   # one of this object's related-to fields
name = "log_a_call"
label = "Log a call"
fields = ["name", "platform.activities:description"]
presets = { "platform.activities:type" = "call", "platform.activities:status" = "completed" }
```

Whenever an object enters the field's allowlist, it gains a create quick
action of that name that makes a record of the declaring object, with the
field set to the current record, the form asking for `fields` and the
`presets` applied on save.
An object that is out of service when it enters the allowlist, because its
own plugin is disabled, gains the action when that plugin is enabled again.

| Setting | Rule |
| --- | --- |
| `field` | The short name of one of the object's related-to fields. |
| `name` | As for field names; unique per declaring object. It becomes the quick action's name. |
| `label` | 1 to 80 printable characters. |
| `fields` | 1 to 20 distinct fields the form asks for: `name`, or API names of the object's declared fields. Not the related-to field itself. |
| `presets` | Up to 20 constants by field API name, checked against the field's type: an option of a picklist, a list of options of a multi-select picklist, a number, `true` or `false`, a date as `YYYY-MM-DD`, a date and time with a zone, or text within the field's length. Lookups and related-to fields cannot be preset. |

An object declares at most 10 related actions. Unknown keys are refused, and
a broken rule refuses the manifest when it is read
(`ManifestError::InvalidObjectField`, naming `related_actions/<name>`).

What the engine does with them:

- **On entry only.** The action is created when an object enters the
  allowlist: when the plugin's objects come into service (at install and
  on every resume, for objects in the starting list), when an
  administrator adds the object, and, for a declaration a new plugin
  version adds, for every object already in the list. The engine remembers
  per declaration which objects it was offered to (`related_actions` in
  both stores), and forgets an object when it leaves the allowlist. An
  action an administrator deleted therefore stays deleted until its object
  leaves the allowlist and enters it again.
- **An ordinary workspace action.** Once created, administrators may edit,
  reorder or delete it like their own. Upgrades do not touch it; a changed
  declaration applies to objects entering the allowlist afterwards.
- **Never in the way.** It is created only if the object has no quick
  action of that name and fewer than 10 actions, and only if it passes the
  same checks as an administrator's action. Otherwise it is skipped and
  the skip is audited as `objects.quick_action.skipped`, with the reason
  (`quick_actions.duplicate_name`, `quick_actions.limit_reached` or the
  check's code); the allowlist change or resume still succeeds. A skipped
  object counts as offered.
- **Hidden with the plugin.** While the plugin is disabled, an object's
  create actions that make its records are left out of the quick-action
  list, and come back unchanged when it is enabled.
- **It grants nothing.** Running it is the record create API with the
  member's own permissions, sharing, validation rules and automations
  (ADR 0032 §3); members without `create` on the declaring object cannot
  use it.

## Activity timeline

An object may declare how its records appear on the Activity timeline
(ADR 0033 §4) of the records they point at, at most once:

```toml
[objects.timeline]
through = ["related_to", "who"]                # lookup or related-to fields that point at the viewed record
date = "due_date"                              # the date or date-time field ordering the timeline
open = { field = "status", equals = "open" }   # optional: open while this picklist has this value
```

`open = "upcoming"` instead makes a record open while its `date` is today or
later (UTC).

| Setting | Rule |
| --- | --- |
| `through` | 1 to 5 distinct short names of the object's lookup or related-to fields, in order of preference: an item names the first one that points at the viewed record. |
| `date` | The short name of an indexed `date` or `date_time` field: the timeline filters and sorts on it. It is required, so `"upcoming"` always has a date. |
| `open` | Optional. `{ field, equals }` names an indexed picklist and one of its options; `"upcoming"` makes a record open while its date is today or later. Without `open`, every record is past. |

Unknown keys are refused, and a broken rule refuses the manifest when it is
read (`ManifestError::InvalidObjectField`, naming `timeline/through`,
`timeline/date` or `timeline/open`).

What the engine does with it:

- **Kept per workspace.** Installing or upgrading the plugin stores the
  declaration with its fields' ids (`timeline_sources` in both stores, per
  workspace, with forced RLS in PostgreSQL); a new version that drops it
  drops it.
- **Domain-neutral.** The kernel serves every source the same way
  (`GET .../records/{id}/timeline`, see the [objects API](../api/objects.md)):
  it does not know what a task or an event is.
- **As the viewer.** Records are read through the query language with the
  viewer's permissions and sharing, like related lists. A suspended object
  (its plugin disabled) and an object the viewer cannot read contribute
  nothing.
- **Which records.** A source is followed through each `through` field that
  can point at the viewed record's object: a lookup to it, a related-to
  field whose allowlist names it, or one still holding a value to one of
  its records after the object left the allowlist.

## Starting automations

An object may declare automations the engine adds when it creates the
object (ADR 0037 §6). Each one sets values on the record being saved,
before it is saved, from formulas over the record:

```toml
[[objects.automations]]
name = "probability_from_stage"
description = "Sets the probability to the stage's weight when the stage changes"
trigger = "create_or_update"           # create, update or create_or_update
condition = "IF(ISNEW(), ISBLANK(platform.sales:probability), ISCHANGED(platform.sales:stage) && !ISCHANGED(platform.sales:probability))"
set = [{ field = "probability", formula = "PICKLISTWEIGHT(platform.sales:stage)" }]
```

| Setting | Rule |
| --- | --- |
| `name` | Unique per object: a lowercase letter, then lowercase letters, digits or single underscores. |
| `trigger` | `create`, `update` or `create_or_update`. |
| `condition` | Optional. A boolean formula of at most 2,000 characters; without one, the automation runs on every save its trigger covers. |
| `set` | 1 to 20 values. Each `field` is the short name of one of the object's own fields, set once; each `formula` has at most 2,000 characters. |

Formulas name fields by API name (`<plugin id>:<field>`), as in any
automation (ADR 0022). An object may declare up to 10. Unknown keys are
refused, and a broken rule refuses the manifest when it is read, naming
`automations/<name>`.

What the engine does with them:

- **Added once.** When an install creates the object, the engine adds each
  declaration as a before-save automation of the workspace, through the
  same checks as an administrator's: a formula the engine refuses fails
  the whole install, naming `<object>/automations/<name>/<part>`.
- **Then the workspace's.** Administrators may change, turn off or delete
  it like any other automation. Upgrades never change one and never delete
  one, and a deleted automation stays deleted. An upgrade adds one to an
  object that already exists only when every field it sets is new on that
  object in that same upgrade. If the workspace has an automation of its
  name, it is added under a free one (`<name>_2`); if the object has as many
  automations as it may (50), it is left out. Either is audited, as
  `objects.automation.renamed` or `objects.automation.skipped`, and named in
  what the installation reports. Any other automation declared in a later version reaches
  only workspaces that install the object then.
- **Only the record being saved.** It runs before save and sets fields of
  that record only, inside the same save, so validation rules still check
  the result and field history records it. It cannot update other records,
  create records or publish events.

## Quick actions

An object may declare quick actions (ADR 0032): a named change a member
runs in one step, such as Start on a visit. An action sets some fields to
fixed values (`presets`) and asks for others (`fields`):

```toml
[[objects.quick_actions]]
name = "start"
label = "Start"
presets = { status = "in_progress" }
offered_when = { field = "status", values = ["scheduled", "on_the_way"] }

[[objects.quick_actions]]
name = "done"
label = "Done"
fields = ["completion_notes"]          # asked of the member when they run it
presets = { status = "done" }
offered_when = { field = "status", values = ["in_progress"] }
```

| Setting | Rule |
| --- | --- |
| `name` | Unique per object: a lowercase letter, then lowercase letters, digits or single underscores. |
| `label` | 1 to 80 printable characters. |
| `fields` | Up to 20 of the object's own fields (short names, or `name`), each once, that the member fills in. None for an action that only sets its presets, such as Start: one press. |
| `presets` | Up to 20 of the object's own fields set to fixed values, checked against each field's type as a related action's are. An action asks for a field or sets a preset, or both. |
| `offered_when` | Optional: `{ field = "…", values = ["…"] }`, one of the object's single-value picklists and 1 to 50 of its values, each once. The action is offered, and runs, only while the record's value is one of them. |
| `confirm` | Optional, `false` by default. `true` makes the record page and a card always ask for a second press before the action runs, whatever fields it asks for: for a step that cannot be taken back, such as Done. |

An object declares at most 10. Unknown keys are refused, and a broken one
refuses the manifest when it is read, naming `quick_actions/<name>`.

What the engine does with them:

- **The plugin's.** Every install and upgrade puts the object's quick
  actions in line with the manifest: new ones are added, changed ones
  changed and ones no longer declared deleted. They are marked with the
  plugin (`"plugin"` in `GET .../quick-actions`), and administrators may
  neither change nor delete them (`409 objects.plugin_owned`); the Object
  Manager shows them as the plugin's, without Edit or Delete. A workspace
  action of a name the plugin declares does not keep the plugin's out: the
  plugin's takes the name, and the workspace's is kept, unchanged, under
  the first free `<name>_2`, `<name>_3`, … (`renamed` in the install's
  outcome, audited as `objects.quick_action.renamed` with `renamed_to`).
  A declaration an object at its limit cannot take is skipped (`skipped`
  in the outcome, audited as `objects.quick_action.skipped` with its
  `reason`), and the installation goes on. Validation rules work the same
  way (`objects.validation_rule.renamed`,
  `objects.validation_rule.skipped`). Both audits are written in the
  installation's transaction, so a standalone workspace on a phone keeps
  them too.
- **Offered as the record stands.** The record page shows an action with
  `offered_when` only while the record holds one of its values, and runs it
  through the route below; an action that asks for nothing runs on one
  press, unless it declares `confirm`, which always takes a second.
- **Run as the member.**
  `POST /api/v1/workspaces/{id}/objects/{object}/records/{record}/quick-actions/{name}`
  with `{ "expected_version": 3, "values": { … } }` applies the presets
  over the values the member gave, then saves the record through the normal
  update: object and record permissions, field-level security, validation
  rules, automations, field history and audit, with the change recorded as
  the quick action's. A member who may not edit the record gets
  `403 permission.denied`; an action not offered on the record now,
  `409 quick_actions.not_offered`; a value for a field the action does not
  ask for, `400 quick_actions.field_not_in_action`; a stale version,
  `409 records.version_conflict`. The device bridge serves the same route
  on a standalone workspace, through the same engine, automations, rules
  and history over the phone's own file, and sends it to the server
  otherwise; a standalone workspace's `next` cards offer the actions and
  checklist the same way.
- **On cards.** A `next` card offers the quick actions of its record that
  the member may run there and then (see [Dashboard cards](#dashboard-cards)).

### Journeys

A quick action may say that the member travels to the record once it has
run. On an iPhone, a `next` card that offers the action then opens the way
there, with the route on the phone's own map
([ADR 0041 §10](../adr/0041-field-service.md)):

```toml
[[objects.quick_actions]]
name = "on_my_way"
label = "On my way"
presets = { status = "on_the_way" }
journey = { address = "address", undo = "not_going" }
```

| Setting | Rule |
| --- | --- |
| `address` | One of the object's own address fields: where the member travels to. While it is empty, the card's `address_fallback` stands in for it, as it does on the card and its map. |
| `undo` | Optional: another of the object's quick actions, which takes the journey back in one tap: it asks for no `fields` and prepares no `message`. It is offered only while the member may run it, and asked once. |

The member is on the way for as long as the record holds every value the
action set, so the action sets at least one. A member who cannot read the
address field gets no journey, not even to the address that stands in for it. The app
opens the way's screen where it can draw a map, open directions or open the
message, with only what it can do. The plugin gets nothing back: no position, no
route and no arrival time.

### Messages

A quick action may prepare a text for the member to send from their own
phone, once the action has run
([ADR 0041 §9](../adr/0041-field-service.md#9-on-my-way-texts)). The
platform sends nothing and records nothing as sent.

```toml
[[objects.quick_actions]]
name = "on_my_way"
label = "On my way"
presets = { status = "on_the_way" }

[objects.quick_actions.message]
to = ["job.client_mobile", "job.client_phone"]

[objects.quick_actions.message.template]
en = "Hi[[ {{record.job.client_name|first_word}}]][[, this is {{member.first_name}} from {{workspace.name}}]]. I am on my way."
pt-PT = "Olá[[ {{record.job.client_name|first_word}}]][[, daqui fala {{member.first_name}}, da {{workspace.name}}]]. Estou a caminho."
```

| Setting | Rule |
| --- | --- |
| `to` | 1 to 4 phone fields, tried in order: one of the object's own (`phone`), or one through at most two references (`job.client_phone`, `job.customer.telephone`). A reference is a lookup, a master-detail or a related-to field, which is followed only to the objects its allowlist names. The first the member can read that holds a number is used: an optional `+` and 7 to 15 digits, read up to the first character that is not a digit, a space, `-`, `.`, `(` or `)`, so two numbers in one field are never joined. |
| `names` | Optional: whose each number of `to` is, one entry for each, in the same order. `name` is a path to their whole name; `first`, optional, one to a person's first name: `names = [{ name = "job.customer.name", first = "job.customer.first_name" }, { name = "job.client_name" }]`. A merge field that names any of these says the one that goes with the number used, in a workspace's own text too: a `name` their whole name, a `first` how they are called. Any other field of a person with a `first` who does not have that number is left out. So a message never greets one person at another's number. |
| `template` | A text per language tag, up to 20, `en` among them. Each is one paragraph of plain text, 1 to 500 characters, with at most 12 merge fields. |

Merge fields are <span v-pre>`{{member.first_name}}`</span>, <span v-pre>`{{member.name}}`</span>,
<span v-pre>`{{workspace.name}}`</span>, <span v-pre>`{{record.<field>}}`</span> and
<span v-pre>`{{record.<reference>.<field>}}`</span>; `<field>` is a text, email or phone
field, or `name`. `|first_word` keeps the value's first word; of someone in
`names` it is how they are called: their `first`, or their whole name when
no `first` is declared, the object they are on has no such field, as an
organisation has none, or it is empty or hidden from the member. Fields are
short names in the namespace of the object they are on, or full API names,
another plugin's field on a referenced object among them
(<span v-pre>`{{record.client.example.loyalty:tier}}`</span>). A path that names no
such active field refuses the install. One that leads to an object not in
service, or through a related-to field none of whose objects has it, is
accepted, since an optional plugin may not be enabled yet, and reads as
empty; a workspace writing its own text is refused it until one in service
has it.

A part between `[[` and `]]` is optional: it holds at least one merge
field, holds no other `[[ ]]`, and is left out whole when a merge field in
it is empty. Write a member's or a workspace's name inside one, since
either may be missing; nothing else tidies the words around an empty
merge field. Each part must also read well when the one before it is left
out: in a part of its own, a workspace's name after the sender's
(`, from Acme`) reads as the client's employer once the sender's name is
missing, so keep the two in one part, as above.

The engine writes the message as the member: a field, or a referenced
record, the member cannot read is left out. A member's name that is an
e-mail address or a sign-in identifier counts as missing. The text is cut
to 300 characters, at a word where one is near, with control and
bidirectional formatting characters removed. Only members who manage
objects may replace the text with the workspace's own, which serves every
language and which upgrades keep; if an upgrade leaves that text naming a
field that no longer exists, the workspace goes back to the plugin's and
the audit says why. Only update actions the plugin declares may carry a
message.

The message is prepared wherever the action is run, My day's card and the
record page alike, and is opened only by the iPhone app. The editor's
preview is written by the engine with the administrator's own name and
workspace, so it is what a message will be. The words the app shell uses
around a message name no kind of recipient: the plugin's text does.

## Validation rules

An object may declare validation rules (ADR 0022): conditions under which
a save is refused, with a message for the member.

```toml
[[objects.validation_rules]]
name = "finished_after_started"
description = "A visit finishes after it starts"
condition = "NOT(ISBLANK(platform.fieldservice:finished_at)) && platform.fieldservice:finished_at < platform.fieldservice:started_at"
message = "Finished at must be after Started at."
error_field = "finished_at"
```

| Setting | Rule |
| --- | --- |
| `name` | Unique per object, as for quick actions. |
| `description` | Optional, for administrators. |
| `condition` | A boolean formula of at most 3,900 characters; the save is refused when it is true. |
| `message` | 1 to 255 printable characters, shown to the member. |
| `error_field` | Optional: the short name of one of the object's own fields the message belongs to. |

An object declares at most 20. Like quick actions, they are put in line
with the manifest on every install and upgrade and marked with the plugin.
Administrators may turn one off and on again (`active`), which upgrades
keep, and change nothing else (`409 objects.plugin_owned`). A rule runs on
every save, whoever makes it, over every field, so a field the member
cannot see still counts.

A rule's condition may count related records with
`RELATEDCOUNT('<object>', '<lookup field>', '<condition>')`: the number of
records of `<object>` whose `<lookup field>` points at the record being
saved and, when the condition is given, for which it is true. The
condition is a formula over that object's own fields. The object must be
in the engine and the field one of its lookups to the saved record's
object. Field Service refuses a visit marked done while a required
checklist item is not:

```text
ISPICKVAL(platform.fieldservice:status, 'done') && ISCHANGED(platform.fieldservice:status)
  && RELATEDCOUNT('platform.fieldservice:checklist_item', 'platform.fieldservice:visit',
                  'platform.fieldservice:required && NOT(platform.fieldservice:done)') > 0
```

`RELATEDCOUNT` counts every matching record, whoever may see it, and only
validation rules take it: a formula field using it is refused
(`objects.formula_invalid`), and so is a rule whose counting is broken
(`rules.condition_invalid`).

What a count costs and who may write one:

- **Only when reached.** The rule is evaluated first with nothing counted,
  so `&&`, `||`, `AND`, `OR` and `IF` that settle without the count read no
  related records: above, a visit saved without its status changing to
  done counts nothing.
- **At most 2,000 counted.** A count reads the related records 500 at a
  time, and counts at most 2,000 that meet its condition, out of at most
  20,000 it reads. A rule that would count more cannot be checked, and the
  save is refused with `records.validation_rule_too_many`, whose message
  names no rule (the shell words it in the member's language). Thousands
  of items that do not meet the condition, such as ones not required, do
  not stop the save.
- **Counting what its author may see.** A plugin's rule counts only its own
  objects' records or a dependency's (`rules.counting_outside_plugin`
  otherwise). A workspace rule's author needs `objects.manage`, or read and
  view all on the counted object (`rules.counting_not_allowed` otherwise):
  the rule counts every record, and its outcome would say how many there
  are.

## Reports

A plugin may declare saved reports (ADR 0037 §5, ADR 0027) at the top level
of its manifest:

```toml
[[reports]]
name = "open_pipeline_by_stage"        # unique per plugin; never shown
label = "Open pipeline by stage"       # the report's name in the workspace
description = "The amount and number of open opportunities in each stage"
query = "SELECT platform.sales:stage, SUM(platform.sales:amount) amount FROM platform.sales:opportunity GROUP BY platform.sales:stage"
chart = "bar"                          # table, bar, line, pie or metric
label_column = "platform.sales:stage"  # bar, line and pie
value_column = "amount"                # every chart but a table
```

| Setting | Rule |
| --- | --- |
| `name` | A lowercase letter, then lowercase letters, digits or single underscores, up to 63; unique per plugin. |
| `label` | 1 to 80 characters. |
| `description` | Optional, at most 1,000 characters. |
| `query` | A record query (ADR 0019) of at most 10,000 characters, reading the plugin's own objects or its dependencies'. |
| `chart` | `table` (the default) names no columns; `metric` names `value_column`; `bar`, `line` and `pie` name both. |

A plugin declares at most 20. Unknown keys are refused, and a broken rule
refuses the manifest when it is read (`ManifestError::InvalidReport`).

What the engine does with them:

- **Added on enable.** Once the plugin's objects are in service, each
  report is added as a report every member sees, owned by the member who
  enabled the plugin and naming the plugin as `owner_plugin`. Its query is
  checked against the workspace's objects as an administrator's report is:
  it must run, and its chart's columns must exist.
- **Skipped, not fatal.** A report whose query reads another plugin's
  objects, directly, through a lookup or in a subquery, or that the engine refuses, is skipped and audited as
  `reports.plugin_report.skipped` with the reason. Enabling the plugin
  goes ahead.
- **The workspace's to change.** Members who may edit it can change or
  delete a plugin's report. An upgrade updates only reports nobody has
  changed since the plugin last did, and never deletes one; a report the
  workspace deleted is never added again.
- **As the viewer.** A report runs as whoever opens it, with their
  permissions and sharing, like any report.
- **Hidden while disabled.** Disabling the plugin hides its reports, and
  enabling it brings them back unchanged.

## Apps

A plugin may declare apps (ADR 0041 §6) at the top level of its manifest,
beside `[[reports]]`: a named, ordered set of navigation items with its own
home, which the member switches between from the app switcher next to the
workspace name. An app is presentational only and never grants access.

```toml
[[apps]]
name = "sales"                     # unique per plugin; the app's id is "<plugin id>:<name>"
label = "Sales"
description = "Leads, opportunities and pipeline"
icon = "sales"
items = [
  { object = "lead" },                        # the object's list
  { object = "opportunity", view = "board" }, # list, board or calendar
  { report = "open_pipeline_by_stage" },      # one of the plugin's reports
  { page = "reports" },                       # the Reports page
]
```

| Setting | Rule |
| --- | --- |
| `name` | A lowercase letter, then lowercase letters, digits or single underscores, up to 63; unique per plugin. |
| `label` | 1 to 80 characters. |
| `description` | Optional, at most 200 characters. |
| `icon` | One of `sales`, `service`, `visits`, `jobs`, `people`, `organisations`, `activity`, `tasks`, `cases`, `calendar`, `reports` or `map`. |
| `order` | Optional, 1 to 1000. Apps are sent lowest first, and the first one opens for a member who has chosen none. Apps without one come after, by plugin id. |
| `items` | 1 to 30, each naming exactly one of `object` (with an optional `view`), `report` or `page`, and no item twice. |

An `object` or `report` names one of the plugin's own, or one of a
dependency's or optional dependency's as `<plugin id>:<name>`. A `board`
view needs an object with a picklist field, a `calendar` view one with an
indexed date or date-time field. A plugin declares at most 4 apps. Unknown
keys are refused, and a broken rule refuses the manifest when it is read
(`ManifestError::InvalidApp`).

What the engine does with them:

- **Resolved per member.** The UI contributions (`GET /api/v1/workspaces/{id}/ui/contributions`,
  and the device bridge's) carry `apps`, resolved as the caller: an object
  item needs read access to an object in service that the named plugin
  owns; a report item needs the report to be visible to the member and its
  query's object readable; the Reports page is listed only where reports
  exist (not on a standalone device). Items the member cannot read are
  left out, and an app with no readable object or report is not sent at
  all; an app that lists any of its plugin's own needs one of those to be
  readable, not only a dependency's. Its own reports count only where the
  host serves reports. Apps are part of the contributions'
  revision.
- **Unresolved items logged, not fatal.** Enabling a plugin whose app names
  a dependency's object or report the workspace lacks goes ahead; the item
  is logged (`apps.plugin_app_item_unresolved`) and stays hidden. An optional
  dependency with nothing in service in the workspace is expected, and not
  logged.
- **All features.** When no plugin declares an app, or while some
  navigation entry belongs to no app, the shell offers an "All features"
  app with every entry, as before apps. Once the apps cover every entry it
  is not offered, and a stored choice of it is skipped.
- **Defaults in the browser.** The shell opens this device's choice, else
  the member's default, else the first app; both are kept in browser
  storage per workspace and member. **Settings → Open the app in** sets the
  default and clears the device's choice. A link into another app's page, or
  a switch in the app menu, changes the app for that visit only.

An app may also list the cards of its Today home, in order, with
`cards = ["next_visit", "platform.sales:open_pipeline"]`: one of the
plugin's own [dashboard cards](#dashboard-cards) by name, or a
dependency's or optional dependency's as `<plugin id>:<name>`, at most 8
and none twice (`ManifestError::InvalidApp`).

## Who a record's Call dials

A plugin may say, at the top level of its manifest, which numbers a record
of one of its objects is called at, and whose each is
([ADR 0041 §8](../adr/0041-field-service.md#8-my-day-on-the-phone)):

```toml
[[record_calls]]
object = "visit"
numbers = [
  { phone = "job.customer.telephone", name = "job.customer.name" },
  { phone = "job.client_phone", name = "job.client_name" },
]
```

`numbers` has 1 to 4 entries, tried in order. `phone` is a path to a phone
field and `name`, optional, one to a text, as a card's paths are: a field,
or one through at most two references. The first number the member can read
is the one dialled, and its name is the one shown and said, or the number
itself when there is no name to read. One declaration serves the record's
page and a `next` card that shows the record. Each object is declared once
(`ManifestError::InvalidRecordCall`). Declare the same order as a message's
`to`, so the member calls and writes to the same person. An object without
one keeps the shell's own rule: its first phone field, or that of a record
it points to.

## Arrival prompts

A plugin may declare, at the top level of its manifest, what a phone may
ask its member on arriving at a record's address (ADR 0041 §13):

```toml
[[arrival_prompts]]
name = "start_visit"
object = "visit"
action = "start"                 # one of the object's quick actions
starts = "scheduled_start"       # date-and-time fields
ends = "scheduled_end"           # optional
address = ["address", "job.site_address"]
[arrival_prompts.question]       # on the lock screen: names nothing
en = "Are you starting your next job?"
[arrival_prompts.question_here]  # in the app, above the records due
en = "Are you starting a job here?"
[arrival_prompts.accept]
en = "Start job"
[arrival_prompts.decline]
en = "Not now"
```

The declaration is inert: it grants nothing, and nothing is asked until a
member turns the prompt on, on their own phone. The phone asks only about
the member's own records of today on which the action is offered, at the
first address path that is not empty, the address a card with the same
fallback shows. When the member may not read that one, nothing is asked. It
needs coordinates or, on iPhone, to have been looked up to its door
(ADR 0046 §4.4). Reading a
manifest checks that the object, action and fields are the plugin's own,
that the action asks for no fields, confirmation or message, that each
text has an `en` entry of plain characters (120 for a question, 40 for an
answer) and that a plugin declares at most four
(`ManifestError::InvalidArrivalPrompt`). A text has no merge field, so it
cannot name a record.

## Activities in progress

A plugin may declare, at the top level of its manifest, which of its
records a phone may show as in progress on its lock screen
([ADR 0054](../adr/0054-notifications-the-phone-writes.md) §2):

```toml
[[progress_activities]]
name = "visit_in_progress"
object = "visit"
when = { field = "status", values = ["in_progress"] }
since = "started_at"             # a date-and-time field
[progress_activities.label]      # on the lock screen: names nothing
en = "Visit in progress"
[progress_activities.setting]    # the member's switch, for both states
en = "Show on the lock screen the visit you are on the way to or working on"

[progress_activities.earlier]    # optional: the state before it
when = { field = "status", values = ["on_the_way"] }
since = "set_off_at"             # an indexed date-and-time field
[progress_activities.earlier.label]
en = "On the way"
[progress_activities.earlier.arrival]   # optional
en = "Arrive about {time}"
```

The declaration is inert: it grants nothing, and nothing is shown until a
member turns it on, on their own phone. The phone then shows the label
and the time since `since` for the member's own record whose `when` field
holds one of the values, the earliest started when there are several. A
member who may not read either field is offered nothing.

`earlier` names one state a record goes through before that one. It is the
same activity under the same switch: a record in it is shown, with its own
label and start, only while none is in progress, the last to enter it when
there are several, and when the record moves on, so does what is shown. It
is for a state the member sets off in: the settings page says of it "the
time since you set off". Its optional `arrival` is shown as well while the
phone knows about when the member arrives, which it does only from a route
they asked for. A member who may not read its `since` is shown
the other state only.

Reading a manifest checks that the object and both fields are the
plugin's own, that `when` is a picklist and names one to 50 of the values
it offers, each once, that `since` is a date-and-time field, that each
text has an `en` entry of at most 120 plain characters with no brace, that
`earlier` follows the same rules with other values of the same picklist and
an indexed `since`, and that a plugin declares at most two
(`ManifestError::InvalidProgressActivity`). A text takes no argument, but
for `arrival`, which has `{time}` exactly once in each language, and
has no merge field, so it cannot name a record. A workspace cannot
relabel it: the words on a lock screen are only ever the plugin's, in the
member's language where the plugin has it and in English otherwise.

## Reminders

A plugin may declare, at the top level of its manifest, before which of
its records a phone may remind its member
([ADR 0054](../adr/0054-notifications-the-phone-writes.md) §2):

```toml
[[reminders]]
name = "next_visit"
object = "visit"
before = "scheduled_start"       # an indexed date-and-time field
when = { field = "status", values = ["scheduled", "on_the_way"] }
[reminders.text]                 # the whole notice: names nothing
en = "{minutes, plural, one {Your next job starts in # minute} other {Your next job starts in # minutes}}"
[reminders.setting]              # the member's switch
en = "Remind me before my next job"
```

The declaration is inert, as an activity's is. Once a member turned it
on, on their own phone, the phone shows the text a number of minutes
before the time in `before`, for the member's own records whose `when`
field holds one of the values. The member picks 10, 15, 30, 45 or 60
minutes; 30 until they do.

Reading a manifest checks the object, `when` and the number of
declarations as for an activity, and that `before` is a date-and-time
field with `indexed = true`, since the phone reads the records soonest
first (`ManifestError::InvalidReminder`). `setting` is a text of the same
kind as an activity's. `text` is one plural message over `minutes` and
nothing around it: each form is a whole sentence of at most 120 plain
characters with `#`, the number, once, and `other` is always given. The
forms are CLDR's (`one`, `few`, `many` and so on), chosen by the language
the text is in. There is no other argument and no merge field, and a
workspace cannot relabel it. An apostrophe is an ordinary character.

## Dashboard cards

A plugin may declare dashboard cards (ADR 0041 §5) at the top level of its
manifest, beside `[[apps]]`: the cards an app's Today home is built from.
A card is declared, not coded: the shell draws it with its own components
from what the engine answers, and a card grants nothing.

```toml
[[dashboard_cards]]
name = "next_visit"                # unique per plugin; the card's id is "<plugin id>:<name>"
label = "Next visit"
description = "Your next visit today that is not done"
presentation = "next"              # list, count, next or report
query = "SELECT name, platform.fieldservice:scheduled_start FROM platform.fieldservice:visit WHERE owner = $me AND platform.fieldservice:scheduled_start = TODAY ORDER BY platform.fieldservice:scheduled_start"
fields = ["platform.fieldservice:scheduled_start"]
target = { object = "visit", view = "calendar" }

[[dashboard_cards]]
name = "requests_to_assess"
label = "Requests to assess"
presentation = "count"
query = "SELECT COUNT() requests FROM platform.fieldservice:request WHERE platform.fieldservice:status IN ('new', 'assessing')"

[[dashboard_cards]]
name = "done_today"
label = "Done today"
presentation = "count"
query = "SELECT COUNT() visits FROM platform.fieldservice:visit WHERE owner = $me AND platform.fieldservice:scheduled_start = TODAY AND platform.fieldservice:status = 'done'"
compare = { query = "SELECT COUNT() visits FROM platform.fieldservice:visit WHERE owner = $me AND platform.fieldservice:scheduled_start = YESTERDAY AND platform.fieldservice:status = 'done'", label = "yesterday" }

[[dashboard_cards]]
name = "open_pipeline"
label = "Open pipeline"
presentation = "report"
report = "open_pipeline_by_stage"
```

| Setting | Rule |
| --- | --- |
| `name` | A lowercase letter, then lowercase letters, digits or single underscores, up to 63; unique per plugin. |
| `label` | 1 to 80 characters. |
| `description` | Optional, 1 to 200 characters. |
| `presentation` | `list` (up to ten records, each with its name and up to three fields), `count` (a number), `next` (the first record, with its fields and its address) or `report` (a saved report, its first 50 rows, grouped or not). |
| `query` | For `list`, `count` and `next`, and only for them: a record query (ADR 0019) whose `FROM` names one of the plugin's own objects or a dependency's or optional dependency's. A `count` card's query selects only `COUNT()` (optionally aliased), without `GROUP BY`; a `list` or `next` card's query selects records, not aggregates. |
| `fields` | For `list` and `next`, and only for them: up to 3 fields to show beside the record's name, each selected by the query exactly as written, and each a field of the `FROM` object itself (its API name, or a standard field such as `owner` or `created_at`), with no alias or relationship path. |
| `report` | For `report`, and only for it: the name of one of the plugin's `[[reports]]`. |
| `compare` | For `count`, and only for it: an optional comparison period, `{ query = "…", label = "…" }`. The `query` is another `SELECT COUNT() … FROM …` without `GROUP BY` over the card's own `FROM` object, under the same parameters; usually the card's conditions over an earlier date literal (`YESTERDAY`, `LAST_WEEK`, `LAST_MONTH`). The `label` (1 to 40 characters) says what it counts, as the shell shows it under the number: "2 yesterday". Both keys are required, and no other. |
| `actions` | For `next`, and only for it: up to 3 of the `FROM` object's own quick actions, by name, each once, that the card offers. Only these are offered on the card, whatever the workspace adds. |
| `through` | For `next`, and for a `list` with a `map`: `{ lookup = "…", fields = ["…"] }`, one of the `FROM` object's lookups to another of the plugin's objects and 1 to 3 of that object's fields, shown on the card, such as a job's client and instructions. They are read as the member, with field-level security: a field or record they may not read is left out. |
| `through.prefer` | Optional, with `through`: for one of its `fields`, 1 to 4 paths from the looked-up record read before it, the first with a text shown in its place: `prefer = { client_name = ["customer.name"] }`. A member from whom the field itself is hidden sees neither. |
| `prefer` | For `list`, and only for it: the same for one of the card's own text `fields`, by its API name, with paths from the card's record. |
| `address_fallback` | For `next`, and for a `list` with a `map`: `<lookup>.<address field>` of another of the plugin's objects, the address shown, and placed on the map, for a record whose own is empty. Never used when the member may not read the record's own (for `next`, the object's first address field, the plugin's before a workspace's), nor for one that merely lacks coordinates. |
| `map` | For `list`, and only for it: an optional map of the card's records on a device that has one (the iPhone app, ADR 0041 §10), `{ address, starts, ends, status }`. Each names a field of the card's `FROM` object, which must be the plugin's own: `address` an address field, `starts` and the optional `ends` date and time fields, and `status` a picklist whose options' outcomes say which records are finished. |
| `checklist` | For `next`, and only for it: an optional checklist of records under the card's record, `{ object, field, done, required, order, shown_when }`. `object` is one of the plugin's own objects; `field` its lookup to the card's `FROM` object; `done` and the optional `required` its boolean fields; the optional `order` a number field to sort by; the optional `shown_when = { field, values }` a picklist of the card's object and some of its values, outside which the checklist is not shown. |
| `target` | Optional: where the card's heading links, `{ object = "…" }` (with an optional `view`) or `{ report = "…" }`, named as app items name them. By default, the list of the query's `FROM` object, or the card's report. |

A path is a field, or one through at most two references, a card's
`through` lookup counted, by short names: `customer.name`,
`job.customer.telephone`. The contract checks each against the plugin's own
objects; past a reference to another plugin's, the engine reads nothing
where there is no such field.

A plugin declares at most 12 cards. Unknown keys are refused, and a broken
rule refuses the manifest when it is read
(`ManifestError::InvalidDashboardCard`). The contract checks what it can
from the text: the query's shape for its presentation, its `FROM` object,
the fields it selects and the plugin's own objects, fields and reports. The
engine checks the rest, for each member, every time.

Queries may use `$me`, the member looking at the card, and the relative
dates such as `TODAY` (in UTC until workspaces have a time zone). Nothing
else is supplied to them. Only indexed fields may filter or sort
(`query.field_not_indexed`); any field may be shown.

What the engine does with them:

- **Offered per member.** The apps in the UI contributions carry `cards`,
  each with its `id`, `label`, `description`, `presentation` and `route`
  (the target, or `null` when the member cannot open it). A card is
  offered only when its query, or its report's, plans for the member:
  every object it reads readable and in service, and every field it
  selects, filters, sorts or groups on readable under field-level
  security. A card that fails is left out, never run with the condition
  dropped. A report card needs its report visible to the member
  (ADR 0027), and is left out where reports are not served (a standalone
  device).
- **Answered as the member.** `GET /api/v1/workspaces/{id}/dashboard-cards/{card id}`
  (and the device bridge's, over the replica) runs the card through the
  normal query path, so sharing applies: a list shows, and a count counts,
  only records the member can open. A `list` shows at most 10 records,
  whatever the query's `LIMIT`; a `next` card's record carries the object's
  first address field, so the shell can offer Open in Maps and Directions,
  and no address when the member may not read that one. A card that does not exist and one the member may not
  use are both `404 resource.unavailable`.
- **Compared as the member.** A `count` card with `compare` is offered
  only when both its queries plan for the member, so a comparison over a
  field the member cannot read hides the card, never shows it without
  the comparison. The comparison is counted through the same query path,
  so it too counts only records the member can open; one that fails when
  answered makes the card `404 resource.unavailable`.
- **With their plugin.** A suspended plugin's cards are neither offered
  nor answered.

The answers, by presentation:

```json
{ "id": "platform.fieldservice:todays_visits", "plugin": "platform.fieldservice",
  "label": "Today's visits", "presentation": "list",
  "route": "/o/platform.fieldservice:visit?view=calendar",
  "records": [{ "id": "vis…", "name": "Boiler service",
                "route": "/o/platform.fieldservice:visit/vis…",
                "fields": [{ "key": "platform.fieldservice:status", "label": "Status", "value": "scheduled" }] }] }

{ "id": "platform.fieldservice:requests_to_assess", "presentation": "count", "count": 3, "…": "…" }

{ "id": "platform.fieldservice:done_today", "presentation": "count", "count": 5,
  "compare": { "label": "yesterday", "count": 2 }, "…": "…" }

{ "id": "platform.fieldservice:next_visit", "presentation": "next", "…": "…",
  "record": { "id": "vis…", "name": "Boiler service", "route": "…", "fields": [],
              "address": { "line1": "Rua Augusta 100", "locality": "Lisboa", "country": "PT" } } }

{ "id": "platform.sales:open_pipeline", "presentation": "report", "…": "…",
  "report": { "id": "…", "name": "Open pipeline by stage", "chart": "bar",
              "label_column": "platform.sales:stage", "value_column": "amount" },
  "columns": [{ "key": "platform.sales:stage", "type": "picklist" }, { "key": "amount", "type": "number" }],
  "rows": [{ "platform.sales:stage": "proposal", "amount": 12000, "opportunities": 2 }] }
```

On a device, a `list` card with a `map` also answers `map` (the server,
whose pages have no such map, answers the plain list), with its `object` and the API
names of `starts`, `ends` and `status` and, as `address`, a key the shell
hands back to the device's map as it is (it also says what the card falls
back to); and in each record its
`address`, a `map` with the values of `starts`, `ends` and `status`, and
the fields of `through`. A member who cannot read the address, the start or
the status gets none of these, and the card is a plain list; an end they
cannot read is left out. They are fields, not a map: coordinates reach the
phone's map from the shell ([the map](device-plugins.md#the-map)).

A `next` card's record carries its `version` and, when the member may read
one of the numbers [its object is called at](#who-a-records-call-dials),
`call`: the `number`, a leading `+` and digits, and the `name` that goes
with it when they may read one. Its answer also carries:

- `actions`: those of the card's declared `actions` the member may run
  now, in the card's order: offered on the record (`offered_when`), on a
  record the member may edit, and setting presets the member may set. Each
  has its `name`, `label` and the `fields` it asks for, with their `key`,
  `label` and `type`; a field the member may not edit is left out, and the
  action still offered without it. The card asks only for text and long
  text: an action asking for a field of another type is not offered on the
  card (the record page has it). The shell runs them through the quick
  action route, as the member.
- `through` on the record, when the card declares it: the fields read
  through its lookup, each with its `key`, `label`, `type` and `value`.
  They are plain text (text, long text, email or phone; the manifest
  refuses other types), read as the member, so a record they cannot open
  or a field hidden from them gives nothing, and cut to 280 characters with
  an ellipsis. The card clamps a long note to four lines.
- On each action, `confirm`: whether it asks for a second press. The card
  then shows Confirm (named "Confirm" and the action's label for
  assistive technology) and Cancel after the first press, whatever the
  action asks for. Only the
  plugin's own actions of the card's names are offered, never a workspace
  action of the same name.
- `checklist`, when the card declares one and its `shown_when` holds: the
  `object` and `done` field, and up to 50 `items` under the record, each
  with its `id`, `name`, `done`, `required`, `version` and whether the
  member may tick it (`editable`: they may edit the item and its done
  field). Items are read as the member, so only those they may open are
  listed; ticking one is a normal update of that record.

```json
{ "id": "platform.fieldservice:next_visit", "presentation": "next", "…": "…",
  "record": { "id": "vis…", "version": 4, "…": "…",
              "through": [{ "key": "platform.fieldservice:client_name", "label": "Client name", "type": "text", "value": "João Ferreira" }] },
  "actions": [{ "name": "done", "label": "Done",
                "fields": [{ "key": "platform.fieldservice:completion_notes", "label": "Completion notes", "type": "long_text" }] }],
  "checklist": { "object": "platform.fieldservice:checklist_item", "done": "platform.fieldservice:done",
                 "items": [{ "id": "chk…", "name": "Close the stopcock", "done": false, "required": true, "version": 1, "editable": true }] } }
```

On the web, the `next` card shows its record's first two date-time fields
as its period, on the label's row; the record's name; the `through` fields
(a long text as a note); the address on one line; then **Navigate** (the
Directions handoff to the member's maps, ADR 0041 §3) with **Call** (the
phone's dialler) beside it, and the actions side by side under them, each
on a line of its own when large text leaves no room; an action that asks for fields
opens them on the card first, and its button then reads Confirm. With
actions, the card's description gives way to them. A pressed button stays
busy, and keeps focus, until the card's new answer is in. A
refusal is shown on the card in the member's language, with the rule's
message, and the card is read again after every change.

A `next` card with no record answers `"record": null`; a `count` card
without `compare` answers no `compare`. User fields such as `owner` are
user IDs.

The app gives its cards and their order. On the web, a member may reorder
an app's cards and hide or show them (**Customise** on Today); a `next`
card stays first but may be hidden. That arrangement is kept in the
browser on this device, per workspace, member and app, and never adds a
card: one the app no longer offers is ignored, and a newly offered one
appears at the end. Syncing it across devices is on the roadmap.

## Guided creates

A plugin may declare guided creates (ADR 0046) at the top level of its
manifest: a step-by-step journey that makes one of its objects and the
records around it, all at the end. A guided create is declared, not coded:
its steps are the platform's own kinds, and it grants nothing.

```toml
[[guided_creates]]
name = "new_request"               # unique per plugin; its id is "<plugin id>:<name>"
label = "New request"
object = "request"                 # one of the plugin's own objects

[[guided_creates.steps]]
name = "customer"
kind = "pick_or_create"
title = "Who is the customer?"
objects = ["platform.contacts:account", "platform.contacts:contact"]
create_options = ["new_individual"]
sets = { account = "@{customer.account}", reported_by = "@{customer.id}" }
fallback_fields = ["client_name", "client_phone"]

[[guided_creates.steps]]
name = "property"
kind = "place"
title = "Where is the work?"
object = "platform.contacts:property"
address_field = "address"
relationship = { object = "platform.contacts:property_contact", role_field = "roles", primary_field = "primary_contact" }
sets = { property = "@{property.id}" }
fallback_fields = ["address"]

[[guided_creates.steps]]
name = "work"
kind = "fields"
title = "What's needed?"
fields = ["name", "description"]

[[guided_creates.create_options]]
name = "new_individual"
label = "New individual"

[[guided_creates.create_options.records]]
name = "household"
object = "platform.contacts:account"
values = { type = "consumer" }

[[guided_creates.create_options.records]]
name = "person"
object = "platform.contacts:contact"
fields = ["first_name", "last_name", "mobile", "email"]
values = { account = "@{household.id}" }
```

| Setting | Rule |
| --- | --- |
| `name` | A lowercase letter, then lowercase letters, digits or single underscores, up to 63; unique per plugin. Step, create option and record names follow the same rule, unique where they are declared. |
| `label`, `title` | 1 to 80 characters. |
| `object` | One of the plugin's own objects: the record the journey makes. |
| `steps` | 1 to 8, in order, the review included. A `review` step, if declared, is last; one is added if not. |
| `kind` | `pick_or_create`, `place`, `fields`, `optional_record` or `review`. Each kind takes only its own keys (below). |
| `objects` | `pick_or_create` only: 1 to 4 objects it searches, the plugin's own or a dependency's or optional dependency's (`<plugin id>:<name>`). |
| `create_options` | `pick_or_create` only: up to 4 of the guided create's create options, by name. Each create option is offered by exactly one step. |
| `object`, `address_field`, `relationship` | `place`: the object it finds or makes, its address field, and optionally the relationship object made with it, with its `role_field` and the place's `primary_field`. `optional_record`: `object` only, another plugin's object, or one of its own with a `main_field`. |
| `main_field` | `optional_record` only: a lookup on its object to the record being made. The optional record is then made after it, pointing at it; it is not asked, the step sets no `sets`, and no step's `sets` reads it. Leave it out for another plugin's object. |
| `fields` | `fields`: 1 to 12 fields of the record being made. `optional_record`: up to 12 fields of its object. |
| `sets` | Fields of the record being made, each a lookup or related-to field set once across the journey, from `@{<step>.id}` or `@{<step>.<field>}` of this step or an earlier one that picks or makes a record (`pick_or_create`, `place` or `optional_record`). A `<field>` must be declared by the step's object when that is one of the plugin's own; a dependency's is checked when the plugin is enabled. |
| `fallback_fields` | Fields of the record being made that the step asks for instead when one of its objects is not in service in the workspace. |
| `[[guided_creates.create_options]]` | A `name`, a `label` and 1 to 4 `records`, each with a `name`, an `object`, the `fields` the member is asked for (up to 12) and `values` set without asking: a literal of up to 255 characters, or `@{<record>.id}` for a record made earlier in the same option. |

A plugin declares at most 8 guided creates, and one makes at most 10
records in all, counting the record it makes, the largest create option of
each step, a place and its relationship, and an optional record, so it
always fits in one composite. Unknown keys and kinds are refused, and a
broken rule refuses the manifest when it is read
(`ManifestError::InvalidGuidedCreate`). The contract checks what it can
from the text: the plugin's own objects and fields, that other objects are
its dependencies', the shape of each step and the references. What a
dependency's objects declare is checked when a workspace enables the
plugin.

Guided creates are served in the UI contributions (`guided_creates`, on
the server and on a device), resolved for each member by the engine. A
guided create grants nothing, so a member is served only what they could do
by hand:

- **Only members who may create its object** are offered it, and only
  while the object is in service and belongs to the plugin. Everyone else
  uses the full form.
- **Every name is an API name**, as the record API takes it: objects as
  `<plugin id>:<name>`, and fields as `<plugin id>:<field>` of the object's
  plugin, except the record's `name`.
- **Fields the member may not edit are not asked**, in any step or create
  option, and neither are fields the workspace does not have.
- **A step whose objects are not all in service** is served as a `fields`
  step marked `fallback`, asking its editable fallback fields. A step whose
  objects are in service but which the member cannot use (they read none of
  a `pick_or_create` step's objects and may use none of its create options;
  they cannot read the place or its address field; they cannot create the
  optional record) is left out.
- **A create option** is offered only when the member may create every
  record it makes and set every value it sets. **A place's relationship** is
  offered only when the member may create it; the member may make a new
  place only when they may create it with its address (`can_create`).
- **`sets`** are served as `{ field, step, part, from_fields }`, kept only
  when the member may edit the field and is shown the step it names.
  `part` is what the manifest reads: `id`, or a name after the step's name
  (`@{customer.account}`). For a field of what that step picked,
  `from_fields` gives that field's API name for each of the step's objects
  on which the member may read it, since objects of different plugins name
  it differently. `from_fields` is empty for the record's own id. A part
  that names one of the step's objects (`account` for
  `platform.contacts:account`), or a record one of its create options
  makes, means that record's id. A set with none of these is dropped.
- **A guided create with nothing left but its review** is not offered.

The review is served as declared; the shell adds one when the plugin does
not declare it. A workspace's contributions revision covers its guided
creates. When a workspace enables the plugin, the objects and fields of
dependencies its guided creates name that the workspace lacks are logged
(`guided_creates.plugin_guided_create_unresolved`); no member is asked for
them, and enabling goes ahead.

### The wizard

The web shell runs a guided create wherever New appears for its object: the
object page's New button and global New, which also offers plugin objects
that have one. It is a side panel on a wide screen and full screen on a
phone, one step at a time, with Back, the step's title as its heading, and
**Use the full form** on every step.

- **`pick_or_create`** searches the step's objects as the member (only
  records they can read are found), showing the record that a `sets` entry
  reads from each result, such as a contact's account. Or the member picks
  a create option and fills in its records.
- **`place`** finds an existing record, or, with `can_create`, makes a new
  one from a typed address.
- **`fields`**, fallbacks included, ask for fields of the main record.
- **`optional_record`** is made only when the member ticks it; one with a
  `main_field` is made after the main record, pointing at it.
- **The review** shows what each step will do, with Change on each.

Nothing is made until the member selects Create. Then everything goes in one
all-or-none composite, as the member: the records of each create option,
each new place and each optional record, in step order, then the main
record with its fields and every step's `sets`, then each optional record
with a `main_field`. If the composite fails,
nothing is kept, and the step that owns the failing record opens with the
error and what the member typed. A guided create the shell cannot read in
full is not offered: New opens the full form instead.

## Themes

A plugin may declare up to eight themes ([ADR 0047](../adr/0047-themes.md)). A theme is data only: colours for named roles by day and at night, two type families from the list the app bundles, corner radii, a density, a motion level and an ornament the app draws. It never holds CSS, scripts, URLs or fonts, and it needs no capability grant, because it gives the plugin access to nothing.

```toml
[[themes]]
name = "tuga"
label = "Tuga"
description = "The Portuguese flag: green and red, with the armillary sphere's gold."
type = { display = "rubik", text = "rubik", display_weight = 800 }
shape = { control = 12, card = 14, hero = 20 }
density = "comfortable"
motion = "gentle"
ornament = "flag"

[themes.light]
canvas = "#ffffff"
surface = "#f5f7f4"
text = "#14201a"
primary = "#006b3c"
on_primary = "#ffffff"

[themes.dark]
canvas = "#0d1611"
surface = "#15211a"
text = "#eef5f1"
primary = "#ffd23f"
on_primary = "#0d1611"
```

The example shortens both modes: each must give every role in the table below, and no other.

| Key | What it holds |
| --- | --- |
| `name` | The theme's id in the plugin, `[a-z][a-z0-9_]{0,31}`, once per plugin. The theme is known as `<plugin>:<name>`. |
| `label` | Its name as people see it, 1 to 32 characters. A proper noun, never translated. |
| `description` | Optional, up to 160 characters, translated like other labels. |
| `type` | `display` and `text`: `archivo`, `dm_sans`, `figtree`, `fraunces`, `manrope`, `nunito`, `plus_jakarta_sans`, `rubik` or `young_serif`. `display_weight` from 400 to 900, and an optional `display_width` from 75 to 100. |
| `shape` | Corner radii from 0 to 32 pixels for `control`, `card` and `hero`; `control` may be `"full"` for pill buttons and one-line fields; panels and fields of several lines then take the `card` radius. |
| `density` | `compact`, `comfortable` or `spacious`. |
| `motion` | `none`, `minimal`, `gentle` or `expressive`. Reduced motion on the device always wins. |
| `ornament` | `none`, `stripes`, `tiles`, `rings`, `flag`, `petals`, `stitch` or `elephant`. |
| `light`, `dark` | A `#rrggbb` colour for each role: `canvas`, `surface`, `surface_muted`, `text`, `text_muted`, `line`, `line_strong`, `primary`, `on_primary`, `hero`, `on_hero`, `link`, `positive`, `positive_text`, `caution`, `caution_text`, `danger`, `danger_text`, `rail` and `on_rail`; optionally `ornament_1` and `ornament_2`. |

Every pair of colours that text or a control sits on must meet WCAG 2.1 AA in both modes: 4.5:1 for text, 3:1 for field borders and the primary colour. A manifest with a theme that fails is refused with `ManifestError::InvalidTheme`, naming the theme, a stable reason (`invalid_name`, `invalid_text`, `out_of_range`, `unknown_font`, `unknown_ornament`, `unknown_role`, `missing_role`, `invalid_colour`, `too_many` or `contrast`) and the field, for example `contrast at light.line_strong:canvas (1.82:1)`. Focus rings, safe areas, touch targets and text sizes stay with the app whatever a theme says.

## Names in other languages

A manifest's labels are in its `source_language`, `en` unless it says
otherwise. A package may give them in other languages, one file each, in
`locales/<language>.toml` next to `plugin.toml` (ADR 0042 §4). The language
is one Limiara ships or its parent: `pt` serves every Portuguese, and a
`pt-PT` file would only add what differs. The keys are the manifest's own
API names. In `locales/pt.toml`:

```toml
description = "Pedidos, trabalhos e visitas"

[objects.job]
label = "Trabalho"
plural_label = "Trabalhos"
name_label = "Título"
description = "O trabalho combinado com um cliente"

[objects.job.fields]
status = { label = "Estado", options = { scheduled = "Agendado", done = "Concluído" } }

[objects.visit.quick_actions]
start = { label = "Iniciar" }

[objects.visit.validation_rules.done_stays_done]
message = "Esta visita está concluída e não pode ser reaberta."
```

| Table | Keys |
| --- | --- |
| (top of the file) | `description`, the plugin's own |
| `objects.<object>` | `label`, `plural_label`, `name_label`, `description` |
| `objects.<object>.fields.<field>` | `label`, `description`, `options.<value>` |
| `objects.<object>.quick_actions.<action>`, `.related_actions.<action>` | `label` |
| `objects.<object>.validation_rules.<rule>` | `message`, `description` |
| `reports.<report>`, `apps.<app>` | `label`, `description` |
| `dashboard_cards.<card>` | `label`, `description`, `compare.label` |
| `guided_creates.<create>` | `label`, `steps.<step>.title`, `create_options.<option>.label` |
| `themes.<theme>` | `description`; a theme's name is the same in every language |
| `ui.navigation.<item>`, `ui.field_zones."<resource>".<zone>` | `label` |

Texts that already carry their languages in the manifest (message
templates, arrival prompts, activities in progress and reminders) stay
there. A field a plugin adds to another plugin's object has no key yet
and is shown in the source language. A plugin's name is not translated. A key left out is shown in the
parent language, then in the source language.

Translations are shown as they are: markup and message syntax in them mean
nothing. A package is refused whole, and the plugin is not enabled, when one
fails:

| Code | Reason |
| --- | --- |
| `plugin.translation_language_not_allowed` | The file's language, or `source_language`, is not a shipped language or its parent, or the file is for the source language. |
| `plugin.translation_unknown_key` | The manifest of this version declares nothing at the key. |
| `plugin.translation_too_large` | A text is longer than the source may be, or the files pass 128 KiB together. |
| `plugin.translation_invalid_text` | A text is empty, starts or ends with a space, holds a control, invisible, private or unassigned character, or has more than two combining marks in a row. |
| `plugin.translation_label_conflict` | Two fields or quick actions of an object, or two values of a field, would look alike. |
| `plugin.translation_invalid_file` | The file is not TOML of this shape. |

The kernel installer keeps them for the workspace with the plugin's
definitions, replaces them when they change and removes them with the
plugin. A translation is shown only while the definition carries the label
it was made for, so a report the workspace renamed keeps its name in every
language. On a phone, new translations reach a workspace when the updated
app opens it, whatever the plugin's version. On a server they arrive when a
version is enabled, so give a package with new translations a new version.

A translation may equal a label the workspace gave a field of its own: both
are shown, and an answer by voice is then given to neither.

## Enabling, upgrading and disabling

| Plugin change | What happens to its objects in the workspace |
| --- | --- |
| Enable | The kernel creates the declared objects and fields that are missing, and brings the labels, descriptions, options and flags of existing ones in line with the manifest. Then they come into service. |
| Enable again, or enable a new version | The same, idempotently. A field the manifest no longer declares stays, with its values. A picklist option it no longer declares stays, inactive. A related-to field keeps the workspace's allowlist. New related actions are offered to the objects already allowed. Timeline declarations are replaced, or dropped with the manifest's. |
| Disable | The objects are suspended: describe, lists, records, queries, search, related lists, global New, navigation and device replicas treat them as missing. Nothing is deleted. |
| Enable after disabling | They come back unchanged, records included. |
| Remove | They stay suspended and keep their records for export; their names in other languages are removed. Reinstalling brings them back. No purge happens yet. |

A **dormant** object (`dormant = true`, ADR 0035 G11) is created like any
other but does not come into service when the plugin is enabled. The
kernel brings it into service only when the plugin wakes it, as its own
step (for Contacts, the cutover of a migrated workspace), through the
engine's `wake_plugin_objects`, which only the plugin's installer may call.
From then on the object follows its plugin like any other, until the
plugin puts it back to sleep (below), and an upgrade that still declares
it dormant leaves it awake. Only
a dormant object can be woken; waking an awake one does nothing, and an
object the plugin does not own is refused. Waking returns the objects woken
and the waiting optional allowlist entries that joined related-to fields as
they came into service (`joined`): those naming the woken objects, and any
other that fits by then. The plugin can report them.

The installer can also put an awake object back to sleep through
`sleep_plugin_objects` (for Contacts, a rollback after cutover). The object
becomes dormant again and leaves service with its records, fields and
shares kept, stays out of service when the plugin is enabled again, and
comes back only when it is woken. Putting a dormant object to sleep does
nothing. The plugin's reports stay listed while the plugin is enabled, but
none reads a sleeping object's records. Waking brings every object of the
plugin back into service with the woken ones, so the kernel wakes objects
only while their plugin is enabled.

Enabling is refused, and the plugin stays as it was, when the workspace
cannot take the objects:

| Code | Reason |
| --- | --- |
| `409 plugin.objects_field_type_changed` | A declared field's type differs from the installed field's. |
| `409 plugin.objects_field_incompatible` | A declared field changes its uniqueness, decimal places, lookup target, delete behaviour or `hierarchy`. |
| `409 plugin.objects_key_prefix_changed` | A declared object's key prefix differs from the installed one. |
| `409 plugin.objects_key_prefix_taken` | Another object already uses the key prefix in the workspace. |
| `409 plugin.objects_name_taken` | A declared API name belongs to a definition the plugin does not own. |
| `409 plugin.objects_invalid` | The object engine refuses a declaration. |
| `503 plugin.objects_unavailable` | The plugin's state changed but its objects did not follow yet; repeat the request. |

Every change is made through the object engine by a kernel installer, not
with a member's permissions, and leaves the usual audit entry and
`platform.objects.object-*.v1` or `field-*.v1` event. Their payloads carry
`"plugin": "<plugin id>"`, and the actor is the member who changed the
plugin's state. Suspending and resuming are audited as
`objects.object.suspended` and `objects.object.resumed`, waking a
dormant object as `objects.object.woken`, and putting one back to sleep
as `objects.object.slept`.

## What workspaces may change

Plugin objects are described with `"origin": "plugin"` and
`"owner_plugin": "<plugin id>"`, and their fields with `"origin": "plugin"`.

- **Administrators may** add `custom` fields, validation rules, automations,
  quick actions and object permissions, choose the object's
  `sharing_model` and `grant_hierarchy`, and choose the allowlist of the
  plugin's related-to fields.
- **Administrators may not** otherwise change or delete the plugin's own fields, or
  change the plugin object's labels, description or flags, or delete it:
  the API answers `409 objects.plugin_owned`. Relabelling is the plugin's,
  through a new version.
- **Only installation** creates objects and fields in a plugin's namespace;
  the object API always creates `custom` names.

Role permissions on a plugin object start as for a new workspace object: no
role has any access until an administrator grants it, and only members with
`records.view_all` or `records.modify_all` see its records before then.
Its [assistant policy](../api/objects.md#assistant-policy) (ADR 0034 §4)
is the workspace's too: a manifest cannot declare one, so a plugin object
starts with assistant access off, and only an administrator turns it on.

Formulas, validation rules and queries name plugin fields by their API name,
dots and all: `SELECT name, example.tracker:milestone.name FROM
example.tracker:ticket`. A dotted namespace directly followed by `:` is read
as one name, so traversal into a plugin field goes through a namespaced
lookup, as in `custom:ticket.example.tracker:summary`.
