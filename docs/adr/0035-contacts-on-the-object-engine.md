# 0035: Contacts on the object engine

## Status

Built up to slice 5 (proposed 2026-11-10): slice 6 is in progress and slice 7 is
to do, as below. Builds on ADR 0015 (metadata-driven objects; §6
leaves Contacts on its typed store "until it is migrated"), ADR 0033 §2
(plugin-declared engine objects), ADR 0012 (plugin extensions), ADR 0013
(storage backends), ADR 0014 (standard record fields), ADR 0016 (sharing),
ADR 0017 (field history and change sources) and ADR 0011 (UX). This is a
design; delivery slices are in §8 and `docs/roadmap/README.md`.

Delivered (2026-11-17): gap G1, archiving engine records, on both stores:
archive and unarchive routes (edits needing edit access), `status=archived`
and `status=all` on lists, `archived_at` and `include_archived` in the query
language, `platform.objects.record-archived.v1` and `-unarchived.v1`,
`archived` and `unarchived` history entries, `updated` change-log entries
naming `archived_at`, replicas taking the server's archive state, and the
Archive action on the generic record page. Archived records stay readable
and editable, and are left out of default lists, queries, global search,
lookup pickers and related lists (see `docs/api/objects.md`, "Archiving").
Archiving on a synced device offline is not part of it: the bridge answers
`sync.server_only`. G2 to G11, G17 and G18 are delivered too (below), which completes slice 1's engine gaps,
and so is slice 2 (below). Slice 3 is delivered, in five parts
(below). Slices 4 and 5 are delivered (below), and slice 6 is in
progress: the generic pages open for migrated workspaces without page
customisations. Slice 7 is still to do.

Decided in review (2026-11-10):

- Person's name is split into first and last name as part of the
  migration (§1, gap G17).
- Migrated records are owned by their creator while that user is still a
  member (§2).
- The custom-field read permissions are enforced on the server (§4).
- A manifest may name an optional plugin's objects in a starting
  allowlist, so Activities includes Person and Organisation itself (§7,
  gap G18).
- The 30-day rollback window and the six-month deprecation (§2, §3) are
  confirmed (2026-11-27).
- `customise` (G10) covers automations that write only to the object they
  run on; automations that create or update records of other objects stay
  with `objects.manage` (2026-11-27). Letting a customiser manage
  cross-object automations, within limits still to design, may follow.

Delivered:

- G5, field-level permissions (2026-11-17). A field names an optional
  `read_permission` and `write_permission`, set on workspace fields by
  administrators with `objects.manage` and declared by plugins on their
  manifest fields, stored in both stores and carried to replicas with the
  definitions. Without the read permission a field is hidden from records,
  queries (where it is an unknown field, as ADR 0019 §3 planned), search
  matching and results, history, the change log, replicas, related lists,
  timelines and reports; formulas and roll-ups are computed with full
  access and hidden when they depend on a hidden field. Without the write
  permission, changes are refused with `records.field_not_writable`. System
  context (the kernel, the installer, the G4 migrator once it lands, automations, validation
  rules and lookup filters) bypasses the check, as it bypasses sharing. The
  check is one function that role-based field-level security (#174) extends.
  See [Field permissions](../api/objects.md#field-permissions).
- G2, the recycle-bin purge (2026-11-18). Records 15 days in the bin (an
  engine constant, as ADR 0014 §5) are removed for good by a per-workspace
  worker job that runs as the platform through the store, under the
  workspace's row-level security, in bounded batches: the record with its
  pivots, search terms, shares, history, change-log rows and kept cleared
  lookups. Audit and published events stay; each batch writes one
  `records.recycle_bin.purged` audit entry and one
  `platform.objects.record-purged.v1` event per record. A record undeleted
  meanwhile is never purged. Values on other records pointing at a purged
  record are cleared as system updates, and details go with their master.
  Synced devices hold their recycle bin in the revocation manifest, and a
  record in the server's bin is no longer revoked; change pages carry a
  `purges` count, and a device that sees it move asks for revocations,
  which name the purged records.
- G3, restoring cleared lookups (2026-11-18). Deleting a record keeps each
  lookup value it clears, with the referencing record's version, in a
  tenant-scoped table with forced row-level security; a write to that field
  marks it changed. Undeleting the record puts back each value whose
  referencing record is live and unchanged, as a system update with its own
  version, history, change and `record-updated` event, without validation
  rules or automations, and counts restored and skipped links on the
  undelete response. The clear itself is unchanged (the accepted change).
  See [Recycle bin](../api/recycle-bin.md#recycle-bin).
- G17, names composed from fields (2026-11-21). An object may declare
  `name_from`: two or three of its own text fields and a separator, set by
  administrators on workspace objects (`PATCH /objects/...`) and declared by
  plugins in their manifests. The engine composes the name on every write
  that touches those fields, refuses writes to the name
  (`objects.name_composed`), keeps the fields from being deleted, and
  carries the declaration to device replicas. Changing it renames the
  object's records in the same transaction, as the engine already
  reindexes on a field change, rather than in a background job; each rename
  is a system change with history, a change-log entry and an event. A
  background job can replace this if objects grow too large for one
  transaction.
- G8, long email addresses (2026-11-21). Email fields take a `max_length`
  from 1 to 320, declared on workspace fields, in manifests and when the
  field is changed; without one they allow 255, as before. An address's
  local part has at most 64 characters and its domain at most 255 (RFC
  5321), replacing the engine's former 254-byte limit on the whole address.
- G11, dormant plugin objects (2026-11-21). A manifest object may declare
  `dormant = true`. It is installed suspended and stays suspended when the
  plugin is enabled; the engine's installer-only `wake_plugin_objects`
  brings it into service (audited as `objects.object.woken`),
  after which it follows its plugin like any other object. Both stores keep
  the flag (`object_definitions.dormant`). No kernel route wakes objects
  yet: the Contacts cutover (slice 5) will. Its counterpart, the
  installer-only `sleep_plugin_objects` (2026-12-04), makes an awake object
  dormant again for a rollback after cutover (audited as
  `objects.object.slept`); its records, fields and shares stay.
- G4, importing with preserved identity (2026-11-22). A kernel-only
  caller, `ObjectCaller::migrator`, holds no member permissions or roles,
  so every member path refuses it; only `ObjectService::import_records`
  accepts it, and no request or plugin can build one. It writes up to 500
  records a batch, all or none, each with its internal id, a server-range
  public id of the object's key prefix (a device-range id is refused),
  owner, version, created and updated stamps, and archive and recycle-bin
  state. Values are checked as a write checks them; validation rules and
  automations do not run. Lookups and related-to fields must point at an
  existing record of an object the field allows, whatever its state, so
  targets are imported first. Each record gets a change-log entry (deleted
  ones as deleted) but no event of its own; the batch leaves one
  `objects.records.imported` audit entry naming every record. Supplied
  history entries are kept at their own times with a `system` source. The
  object's record sequence is raised to at least the source's counter and
  past every imported id. Suspended and dormant objects take imports.
  Deferred to slice 3: replacing a record imported earlier (the catch-up
  step), and objects with master-detail or roll-up summary fields, which
  imports refuse (`records.import_unsupported`) because masters' roll-ups
  would not be kept up to date.
- Slice 3, first part: dry run and first copy (2026-11-28). The tool is
  the crate `contacts-engine-migration` (`plugins/contacts/migration`)
  rather than kernel code, because it knows Contacts' records; it reads
  through the Contacts store port in the Contacts execution context and
  writes as the G4 migrator, so neither side's tenancy, RLS or evidence
  is bypassed. The Contacts store gains, on both backends, an export of
  every record in any state in id order, every activity entry of a batch
  oldest first, the last public-id sequence issued, and the state row
  `p_contacts.engine_migration` (forced RLS and the Contacts context on
  PostgreSQL), saved against the version read. The engine gains, for the
  migrator only, an import check (batches imported in one transaction
  that is always rolled back, reporting every record it would refuse)
  and the ids of an import already written.
  - The **dry run** reports records by state, those that would move
    without an owner, names of three or more words, and every value the
    engine refuses, found by the engine's own checks rather than a copy
    of them (telephone numbers, which Contacts never checked, are the
    usual case). It reads every page before the check starts, so no
    Contacts transaction opens while the check holds the engine's, as
    they could share one SQLite file.
  - The **copy** starts only after a dry run with nothing blocking, then
    copies organisations and then people in batches of 500 (the engine's
    import limit, not the 1,000 first planned), saving a checkpoint after
    each. A restart skips records an interrupted batch already wrote;
    catch-up and verification (part three) compare them. Each object's
    numbering is raised to Contacts' counter even when no record is left
    to carry it. The phase ends `copied`, with a count and digest per
    object.
  - **History.** `created` and `archived` activity become lifecycle
    entries (`archived` as the G1 entry rather than a change of
    `archived_at`); `updated` becomes a change with no field values (as
    the `updated` kind since part three).
  - **Checksums.** A record's checksum covers ids, values, owner,
    version, stamps and states, with times to the microsecond, but not
    history, which is compared by count. The per-object digest is a
    wrapping sum of the checksums, so it does not depend on order and a
    restarted copy carries it on.
  - Catch-up and verification came in part three, the administrator
    route, the CLI and abandoning a copy in part four; cutover comes with
    slice 5.
- Slice 3, second part: custom fields and other plugins' values
  (2026-11-28). Each Contacts definition becomes a workspace field
  `custom:<name>` on its object with the definition's id, label,
  description, required, unique, indexed, options and governance, added by
  the migrator to the dormant object (the engine's `import_field`, which a
  restart repeats safely). Text whose longest value or declared
  `max_length` exceeds 255 characters becomes long text; a number's scale
  is the most decimal places its values have, at most 8; `json` values
  become their JSON text in long text. `max_length` stays on the field
  where its type has one (text, long text, email); `min_length`, a phone's
  `max_length`, `minimum` and `maximum` become validation rules named
  `<name>_<limit>`, added the same way. Values move under the engine
  names, and other plugins' values under their G6 extension fields
  (`example.loyalty:tier`). The dry run plans every field inside its
  check, reports what each becomes, and refuses a workspace whose fields
  or values the engine refuses. Text values move as the engine stores
  text: trimmed, and left out when blank, where Contacts kept them as
  typed; checksums are taken of what the engine keeps, and the dry run
  lists each changed value without blocking.
  - **Disabled and archived definitions become read-only fields**
    (decided 2026-11-28). Contacts shows their values but lets nobody
    change them; the engine had no such field, so fields gain `read_only`:
    shown, never changed by any member, administrators included, never
    set by an automation (one that would is refused when defined), set
    only by an import, carried to device replicas, and switched back by an
    administrator. Such a field is not required and gets no rules. A
    field an active automation sets cannot become read-only
    (`409 objects.field_in_use`) until the automation changes.
- Slice 3, third part: catch-up and verification (2026-11-29). The
  engine gains, for the migrator only, a replacement of records it
  imported earlier (`replace_imported_records`: the source's values,
  owner, stamps, version and states, the history entries added since, the
  change logged as an update, a deletion or an undeletion, and unique
  values kept unique), a removal of imported records whose source purged
  them (`remove_imported_records`: in any state, refused with
  `records.import_referenced` while a record outside the removal still
  points to one, and counted as a purge so replicas ask what they hold is
  gone), and reads of the object's record ids, records, history entry ids
  and definition, so the tool compares what the engine holds. An imported
  history entry keeps the id it had at the source.
  - **Catch-up** compares every Contacts record with the engine's copy by
    checksum, rather than trusting stamps: Contacts changes some records
    without one, as when a person loses a purged organisation. A pass
    imports what is new, replaces what changed and removes what Contacts
    no longer holds, people before organisations. Passes repeat until one
    changes fewer than 100 records, at most five at a time; the final
    pass runs under the freeze (slice 5). Custom fields defined since the
    copy are added first. History is compared by entry, under each
    activity event's id, because Contacts records activity after the change
    it describes and sometimes out of order: the entries the engine lacks
    go with the record, however late and wherever in time they fall. A
    catch-up marks the workspace unverified before its first write, so one
    that fails or stops part way leaves no verification behind.
  - **Verification** reads both sides afresh and compares counts by
    state, the per-object digests, each record's checksum and history
    entries, and each custom field's type, label, options and read-only
    flag. It lists up to 100 of each difference and keeps the digests in
    the state row; a catch-up afterwards marks it unverified again.
  - **History without details.** Contacts' `updated` activity kept who
    changed a record and when, not what. The engine's history required a
    field on every change, so it gains an `updated` kind that names none
    ("Changed; details not recorded"), on both stores. Part one mapped
    these entries, and `deleted` and `undeleted` ones, to changes without
    a field, which the engine refuses: a copy of a workspace with any such
    activity failed. They now map to `updated`, `deleted` and `undeleted`.
  - Re-applying a definition Contacts changed after the copy came in
    part five.
- Slice 3, fourth part: the administrator route, the command and
  abandoning a copy (2026-11-29). `GET .../contacts/migration` reads the
  phase and `POST .../contacts/migration` runs `dry_run`, `start`,
  `catch_up`, `verify`, `status`, `rollback` or `cutover`, each needing
  `platform.plugins.manage`, reading included; `catch_up` and `verify`
  join the four actions §2 named. The admin CLI is a `contacts-migration`
  subcommand of the `api` binary, since the platform has no separate admin
  tool: it reads the API's configuration, connects as the application role
  under forced RLS, and runs as a named member who must hold
  `platform.plugins.manage`; a step runs there without a request's time
  limit, which large workspaces need. Before cutover `rollback` abandons
  the copy: the engine's copied records are removed, people first, and
  the phase returns to `legacy`, while the fields and rules the copy added
  stay on the dormant objects for a later copy. It can be repeated, so
  one that stops part way is finished by asking again, and it is refused
  once writes are frozen or the engine serves the workspace. `cutover` is
  refused (`409 contacts.migration_cutover_unavailable`) until slice 5.
  Steps answer stable codes (`contacts.migration_phase`, `_blocked`,
  `_refused`, `_state`, `_unavailable`).
- Slice 3, fifth part: definitions Contacts changes after the copy
  (2026-11-29). Before it copies any record, each catch-up brings every
  custom field the copy made in line with its Contacts definition: label,
  description, required, unique, indexed, maximum length, options,
  governance and read-only (a definition disabled or archived since), and
  the validation rules its limits make, added, changed or removed. Fields
  defined since are added as before. The engine gains, for the migrator
  only, `reconcile_imported_field`, `reconcile_imported_validation_rule`,
  `remove_imported_validation_rule` and a read of an object's rules, on
  any active object, dormant ones included. Uniqueness may change there,
  unlike in a member's edit: its records are indexed again, so values that are
  no longer unique refuse the change (`records.duplicate_value`) and
  nothing changes. A catch-up gives uniqueness up before the records
  move and asks for it again only after them, since the engine's copies
  may still hold duplicates Contacts has resolved; a field that stops
  being unique keeps an index only if its definition asks. The stores now
  write a field's uniqueness on update,
  which no member's edit changes. A field keeps the type and scale it was
  made with, because the records it holds were checked against them:
  when Contacts' data outgrows them (text past 255 characters, more
  decimal places), the value is refused with the engine's error for the
  administrator to fix through the Contacts API. Verification compares
  every one of these properties and the rules, with an undeclared maximum
  length read as the engine's default for the type.
- Slice 4, first part: the v1 reads over the engine (2026-11-29). For a
  workspace in the `engine` phase, the person and organisation reads and
  lists, and the OData people projection, are served by the engine as the
  member, so object permissions, sharing and field permissions apply.
  Each request reads the phase from the state row; every other workspace
  is served by Contacts' store as before, so nothing changes until a
  cutover (slice 5), which is the only way to reach the phase. Records
  come back as the v1 models: `full_name` is the composed name (white
  space collapsed by §1's rule, where Contacts kept it as typed),
  `custom:foo` values are `custom_fields.foo__c` with `json` ones parsed
  back from their text (G13), other plugins' fields are extension values,
  and the lookup is `organisation_id`. Lists run as record queries with
  the v1 search, email, organisation and extension filters, statuses,
  sorts and limits; their cursors carry a prefix, so a cursor Contacts
  issued answers `400 contacts.cursor_invalid` and the client starts
  again. To filter by extension fields as v1 does, extension fields on
  engine objects are now indexed, long text aside (a G6 follow-up). Engine
  errors map onto the v1 codes.
- Slice 4, second part: the v1 writes over the engine (2026-11-29).
  Creating, updating, archiving, deleting and undeleting people and
  organisations, and writing other plugins' values, are served by the
  engine as the member for a workspace in the `engine` phase. Each write
  runs v1's checks first, so v1 clients keep v1's codes for what they
  send, then writes through the engine, where object permissions,
  sharing, field permissions, validation rules and automations apply; what
  the engine refuses comes back under v1's field names (`telephone`,
  `custom_fields.foo__c`, `extensions.<plugin>.<key>`), with a duplicate
  unique value as `custom_field.not_unique`. A `PUT` is a whole record:
  the fields it leaves out are cleared, but for custom fields whose
  definition is disabled or archived, which keep their values, as in v1.
  The name is split into its parts by §1's rule, `json` values are kept
  as their text (G13), and the organisation must be one the member can
  see. Archived records refuse edits and a second archive
  (`409 contacts.version_conflict`), as v1 did, though the engine itself
  lets members edit archived records.
- Slice 4, record activity in the engine (2026-12-01). v1's `/activity`
  lists every write with the record's version after it. Field history
  cannot give that: on the plugin objects `email`, `telephone`, `tags`
  and every `custom:` field keep no history, so an update of only those
  leaves no entry, and no entry carries a version. The engine now keeps
  one activity entry per write on every object, with its version, whatever
  is tracked (ADR 0017, "Record activity"), and `/activity` will be
  served from it. The migrator brings each Contacts activity entry's
  `entity_version` into it, under the event's id. Copies made before this
  hold no activity for their past, so a workspace copied earlier is copied
  again (abandon, then migrate) before its cutover.
- Slice 4, v1 definition writes over the engine (2026-12-03). For a
  workspace in the `engine` phase, the create, update, disable and archive
  definition routes change the `custom:` field and the validation rules
  guarding it together, through the engine's `create_field_guarded` and
  `update_field_guarded`, as the member and under the engine's rules alone
  (ADR 0039 §11, decided 2026-12-03): `customise` on the object with read
  access to its records, or `objects.manage`; `contacts.settings.manage`
  is no longer asked on the engine, by these routes or by the reads. A new
  field gets no read permission (decided 2026-12-03: classification, ADR
  0038, is how such fields are protected). The mapping from a v1
  definition to an engine field (`contacts_plugin::field_plan`) is the
  migration's, so both agree. The engine does not change a field's type,
  scale or uniqueness on a member's edit, so v1 updates that would are
  refused. The definition events follow.
- Slice 4, v1 definition events from the engine (2026-12-03). The worker
  consumer `platform.contacts.engine-events-v1`, the event translator of
  §4, also turns the engine's `field-created` and
  `field-updated` events on a workspace's `custom:` fields of Person and
  Organisation into the four `custom-field-definition-*` events, with the
  same payloads, the engine event as causation and the same actor and
  correlation, written to the outbox in the consumer's transaction. It
  announces only changes made after the workspace's `cutover_at` while it
  is in the `engine` phase, since the typed store announced the rest. A
  field update is a disable or an archive when the field's v1 settings
  name its version as one that change produced (`disabled_versions`, the
  last 16 disables, and `archived_version`); every other update is an
  update, so a change made outside the v1 routes is announced as one.
  Only fields the definition routes read as definitions are announced
  (active, and of a type v1 has), so nothing reaches a v1 consumer that v1
  would not show. The engine's field events name the field's id as well
  as its name (`field_id`, added for this): an event for another field
  that has since taken the name is not announced, and an event without an
  id, published before, is not announced when it is newer than the field.
  Each event keeps the engine event's time, so a delivery released late
  is not moved. The consumer reads the field in the inbox's own
  transaction, in Contacts' execution context, through a read-only engine
  function (`field_in_transaction`): it needs no second connection, so it
  runs on the smallest pool the worker allows, and it is never handed the
  engine's store, whose transactions act as the engine. The field events are new to what the consumer
  receives, so they wait in each workspace until its administrator grants
  them (ADR 0040): until then they are held, and once granted they are
  announced, the held ones included.
- Slice 4, v1 definitions read from the engine (2026-12-01). For a
  workspace in the `engine` phase, Contacts' custom field definitions are
  its `custom:` fields, read as the member: the record reads and writes
  take their custom fields from them, so fields an administrator adds on
  the engine reach v1, and fields whose read permission the member lacks
  do not. The list and get definition routes read them too, asking for
  `contacts.settings.manage` and, on the engine, `customise` on the
  object (§4), together with read access to the object's records:
  customising alone does not show them (decided 2026-12-02).
  v1 checks a custom field name's form only when it names no field, since
  an engine field's name may run past v1's limit once `__c` is added. Each field's plugin settings keep what it cannot hold (the
  v1 type, the schema as v1 took it, a unique field's index flag, and
  whether a read-only field was disabled or archived); the migrator writes
  them with every copied definition, and catch-up brings fields copied
  earlier in line. The field decides the rest: a field made editable
  again reads as active.
- Slice 4, plugin settings on fields (2026-12-01). The v1 custom-field
  routes serve definitions from the engine's `custom:` fields after
  cutover (decided 2026-12-01), but a field does not hold everything a v1
  definition says: `json`, `textarea` and long `text` all become long
  text, disabled and archived both become read-only, and `validation_schema`
  limits become rules an administrator may edit. Fields now keep plugin
  settings, a JSON object the declaring plugin writes through its own
  routes as the member (or the migrator writes when it copies), which the
  engine stores and never reads or sends to clients ("Plugin settings" in
  `docs/api/objects.md`). The custom-field routes keep those v1 details
  there.
- Slice 4, deprecation headers (2026-12-02). Responses of the v1 Contacts
  routes and the OData endpoint carry `Deprecation` (RFC 9745) at the
  workspace's cutover and `Sunset` (RFC 8594) six months later, only for
  workspaces in the `engine` phase (decided 2026-12-02), on successful
  responses only, so a refusal says nothing of the migration; workspaces on
  Contacts' own store get neither. A failed lookup never fails a request.
- Slice 4, the event translator (2026-12-02). The Contacts worker
  consumer `platform.contacts.engine-events-v1` takes the engine's record
  events (created, updated, archived, unarchived, deleted, undeleted) and,
  for People and Organisations in a workspace in the `engine` phase,
  appends the v1 event to the outbox in the inbox's transaction: the same
  type and payload (public id and version), the engine event as
  causation, its correlation, actor and time. An unarchive becomes
  `-updated`.
  It takes only events whose source is the engine and drops other
  objects' and other phases' events, so nothing is published twice while a
  copy runs or after a rollback; the existing activity consumer projects
  the translated events as before, keeping a rolled-back workspace's
  timeline complete. The custom-field definition events follow with the
  definition writes.
- Slice 4, `/activity` over the engine (2026-12-02). For a workspace in
  the `engine` phase, a person's or organisation's v1 timeline is the
  engine's record activity, read as the member: at most 50 entries,
  newest version first, each with its id (a copied entry keeps its
  Contacts event id), action, version, actor and time. An engine
  unarchive appears as `unarchived`, an action v1 never wrote. A record in
  the recycle bin has none to show, as in v1.
- Authors held to their own field access (2026-12-04). Automations,
  validation rules and lookup filters run with every field (G5), so a
  member who customises an object (G10), such as a role the cutover maps
  `contacts.settings.manage` onto, could have an automation copy a custom
  field hidden from them into one they read, or test it through a rule.
  The engine now checks each of them, and every formula field (which they
  inline), when a customiser without `objects.manage` creates or changes
  it, against the fields that member reads, and an automation's
  assignments against the fields they may change; a field hidden from them
  is refused as one the object does not have. Administrators, who set
  field permissions themselves, a plugin's installation and the migrator
  are not held to it. Follow-ups: definitions written before this check,
  or before a field gained a read permission, are not re-checked; a member
  who reads a field can still re-point a formula field another member's
  automation inlines; and a customiser cannot switch off an
  administrator's automation or rule that names a field hidden from them,
  though they may delete it.
- Slice 5, the cutover step (2026-12-04). `cutover` on the
  administrator route and the `api contacts-migration` command hands a
  copied workspace to the engine. It is off unless a deployment sets
  `platform.migrations.cutover_enabled`, and refused (`409
  contacts.migration_plugin_disabled`) for a workspace without Contacts
  enabled, since the wake would bring a disabled plugin's objects into
  service. The steps run in order:
  1. The phase becomes `frozen` in a commit of its own.
  2. On PostgreSQL, the cutover waits up to 30 seconds until no Contacts
     person or organisation event from the last 24 hours lacks the activity
     timeline consumer's inbox marker. Older events are not in flight: their
     delivery failed, and waiting would not bring them. SQLite runs no
     worker, so it has nothing to wait for.
  3. Catch-up passes run under the freeze until one changes nothing, then
     the verification runs. Verification now also compares each `custom:`
     field's read permission.
  4. Each role is granted the §4 object permissions through
     `grant_imported_object_permission`. Roles are read from the
     workspace's role permissions; settings map to `customise` with read on
     both objects.
  5. `cutover_at` is saved, still `frozen`, and the objects are woken as
     the plugin's installer. The engine-events consumer announces the v1
     events of engine changes made at or after `cutover_at` while the
     phase is `frozen` or `engine`, so none made between the wake and the
     switch goes unannounced.
  6. The phase becomes `engine`, keeping `cutover_at`, with a
     `rollback_deadline` 30 days later.

  The copy and every catch-up give the `custom:` fields
  `contacts.people.custom-fields.read` or
  `contacts.organisations.custom-fields.read` as their read permission, so
  the engine hides those values from members without it from the moment
  the objects come into service. Custom fields created through the v1
  routes after cutover still start without one, since only administrators
  set field permissions (G10).

  Recovery depends on how far the cutover got:
  - Anything that fails before the verification passes sends the workspace
    back to `copied`, so writes resume. That covers the timeline still
    behind (`503 contacts.migration_activity_behind`), a final pass that
    does not settle (`503 contacts.migration_unsettled`), a failed
    verification (`409 contacts.migration_verification_failed`, with the
    report) and a value the engine refuses (`409
    contacts.migration_refused`, fixed through the v1 API). If going back
    fails, that error is the answer and the workspace stays frozen; a
    rollback (abandon) releases a freeze whose verification has not passed,
    since nothing has been granted or woken yet.
  - Once verified, the checkpoint records it and the workspace stays
    frozen. Granting, waking and switching can all be repeated, so running
    `cutover` again finishes them without another final pass. That pass
    could otherwise remove engine records members created on objects
    already in service.

  These are ordered, repeatable steps on both stores rather than one
  transaction on SQLite, since the two stores are separate files there.
  Contacts migration 0011 lets the activity timeline record deletions and
  restores: its check allowed only created, updated and archived, so on
  PostgreSQL those events failed to project for ever and would have held
  every cutover at the timeline wait.
  Rollback after cutover and the §7 Activities entries follow (below).
- Slice 5, rollback after cutover (2026-12-04). `rollback` on an `engine`
  workspace, before its `rollback_deadline`, hands it back to Contacts as
  the Reversal below describes (`409 contacts.migration_rollback_closed`
  after the deadline). It first works out the losses while the engine still
  serves the workspace: values in an engine `custom:` field with no Contacts
  definition to hold them (its type has no counterpart, or the engine
  deleted it: `no_definition`), in a field that replaced a Contacts definition
  of that name (`replaced`), or in a field whose read permission is not the
  per-object one every Contacts custom field shares (`restricted`: Contacts
  would show the values to more members than the engine does), counted
  over every record, not only those changed since cutover. Any loss is
  refused with `409 contacts.migration_rollback_lossy` and the list, unless
  the administrator accepts the losses (`accept_losses`,
  `--accept-losses`). It then freezes the workspace with the checkpoint
  marking a rollback, puts both objects back to sleep through the kernel's
  installer-only `sleep_plugin_objects` (audited as
  `objects.object.slept`) while holding the migration state locked, and
  works the losses out again; new ones not accepted stop it before it
  writes, and `cutover` then cancels the rollback and returns the
  workspace to the engine. Otherwise the checkpoint marks the copy back as
  started, after which only `rollback` can finish it, whatever the
  deadline; one stopped before then is not resumed after the deadline.
  Every write back holds the state locked and checks it is the rollback's
  own, so a second run or a cutover cannot interleave. It writes by
  internal id and without events: the definitions as the engine holds
  them, removing those whose field the engine deleted (it keeps the
  field's name and cannot restore the field, so a definition kept would
  only be copied again into a name it refuses), every record the engine
  changed since cutover (organisations first, versions and stamps
  included), every other record holding a lost value, rewritten without
  it so no restricted or deleted value stays readable in the Contacts
  store, the deletion for good of Contacts
  records the engine purged (not the recycle bin, which would let them be
  restored and restart their retention), and each public-id counter raised
  to the engine's own record sequence, so ids of records the engine issued
  and purged are not issued again (`imported_record_sequence`, a
  migrator-only read). The phase returns to `legacy` with the checkpoint,
  checksums, cutover time and deadline cleared, and a
  `contacts.migration.rolled_back` audit entry names the administrator,
  whether losses were accepted, which, and the counts written. Engine
  records and their history, owners and shares stay with the sleeping
  objects, so the dry run and the copy skip records the engine already
  holds and a later migration copies only what differs. Reads answer from
  the Contacts store while the rollback runs. Not carried back: a field's
  own write permission (Contacts has none per field), and stricter read
  permissions an administrator set on the engine are reset to the
  per-object one if the workspace migrates again.
- Slice 5, Activities entries at cutover (2026-12-05). Activities
  declares Contacts as an optional dependency and names
  `platform.contacts:person` in tasks' and events' *Who* and both Contacts
  objects in their *Related to*. Installing it records the entries as
  waiting (G18), since Contacts' objects are dormant; waking them at
  cutover brings them into service in one transaction with the waiting
  entries joining, so Log a call and the Activity timeline reach people and
  organisations at the moment they are engine objects. The kernel's
  `wake_plugin_objects` now returns the entries that joined with the
  objects woken (`ObjectsWoken`), and the cutover report lists them
  (`joined`); a resumed cutover whose objects were already awake lists
  none, as for `woken`. Each entry joins once: a rollback puts the objects
  back to sleep and leaves the entries in the allowlists, where they read
  as a disabled plugin's objects do, and a later cutover adds nothing, so
  an entry an administrator removed stays removed.
- Slice 6, the generic pages (2026-12-05). The workspace's navigation
  decides which pages People and Organisations open. For a workspace on
  the engine, the server points Contacts' two navigation entries at the
  generic object pages (`/o/platform.contacts:person` and
  `/o/platform.contacts:organisation`), keeping their ids, labels, icons,
  order and permissions, and marks the navigation revision so shells
  reload it. A workspace that published patches on any Contacts page, or
  saved a field layout for either Contacts resource (G16), keeps the
  Contacts pages over the compatibility API until engine record layouts
  exist, and so does a workspace on Contacts' store, before cutover or
  after a rollback. A lookup that fails keeps the Contacts pages, which
  work on either store. The shell sends a Contacts link saved before the
  move to the same record on the generic pages (ids are kept), or to the
  object's home for a directory or a new record, replacing the history
  entry so Back does not return to it. Still to come in slice 6: listing
  the G16 customisations in the dry run, and removing the Contacts pages
  and the shell's direct imports of them once no workspace needs them.
- Slices 3 to 5, acceptance on a legacy and a migrated workspace
  (2026-12-05). `scripts/test-contacts-migration-acceptance.sh` runs the
  production `api` and `worker` binaries against PostgreSQL and JetStream
  and drives one workspace through v1 and the administrator route: v1
  writes on Contacts' own store, the dry run, the copy, a write while
  copied, catch-up, verification and cutover (with the Activities entries
  joining), then the same records read back unchanged through v1 and
  through the engine's routes, the v1 journey again on the engine (typed
  and unique values, optimistic versions, paging, a pre-cutover cursor
  refused, the recycle bin across the move, an archived organisation kept
  on a person, `/activity`, a definition change reaching the engine field,
  the deprecation headers, concealment from members without read access,
  and the translated v1 event with its correlation and causation), and
  finally a rollback that brings the engine-era records, updates,
  restored deletions and new select option back to Contacts' store, where
  versions continue. Throughout, a member without a role is refused every migration
  step, and a record's identifier answers as unknown through another
  workspace's paths, v1 and engine alike, even for a member of both. It
  runs in CI with the other acceptance journeys.
- Slice 5, the engine's part of cutover (2026-12-03). Two kernel entry
  points, for the migrator only, let a cutover hand roles their access
  before the objects enter service. `grant_imported_object_permission`
  adds object permissions (§4's read, create, edit, delete, view all,
  modify all and `customise`) to one role on an active object, dormant and
  suspended ones included; it only ever adds, so asking again, or after an
  administrator's own grant, takes nothing away, and it writes nothing
  when nothing changes. `reconcile_imported_field` now brings a field's
  read permission in line too, so the copy and each catch-up keep the
  `custom:` fields' read permissions (§4, G5) as Contacts' definitions say.
  Administrators keep `set_object_permission` and field edits once the
  objects are in service.
- Slice 5, first part: Contacts writes pause while a workspace migrates
  (2026-12-03). Every write to the old store, records, other plugins'
  values and custom-field definitions alike, is admitted as its
  transaction's first step: while the workspace's phase is `frozen` or
  `engine` it is refused with `503 contacts.migrating` and `Retry-After:
  5`, before any record is read, changing nothing, and reads go on. On
  PostgreSQL the admission share-locks the migration state row until the
  write ends, so moving the phase to `frozen` waits for writes already
  admitted and a write that arrives during the change waits for it and is
  then refused; on SQLite the write already holds the workspace file's
  lock. A write the API sent to the old store just before cutover is
  refused the same way, and its retry reaches the engine. The recycle-bin
  purge leaves the old store alone in those phases, since the engine
  purges its own bin (G2). The purge of a removed plugin's values fails
  under the freeze and is retried, and runs on the engine as before: the
  values are already hidden, and a rollback inside the window must not
  bring them back past their retention. Two rules follow for the cutover
  step, which comes next and is the first to set `frozen`: the freeze
  commits on its own before the step touches the old store, so no write
  holding record locks waits on it; and the final pass starts only once
  the activity projection has caught up with events from writes made
  before the freeze, since the copy carries that activity as history.
- Slice 2, dual definitions (2026-11-27). Contacts' manifest declares
  `platform.contacts:person` and `platform.contacts:organisation` with the
  §1 fields, prefixes `per` and `org`, `read_write` sharing and tracked
  history, dormant (G11) and out of navigation, with `resource` mapping
  `platform.contacts.person` and `platform.contacts.organisation` (G6).
  Installing or enabling Contacts creates them out of service and empty in
  every workspace, while the typed store keeps serving people and
  organisations; fields other plugins add to those resources become
  fields of the objects, out of service with them. Person's name is
  composed from `first_name` and `last_name` (G17); its name parts, email
  and telephone are classified `personal`, an organisation's email and
  telephone `internal`, each with a purpose (G9). Reverting the manifest
  leaves the definitions suspended and empty. Navigation for them comes
  with the UI slice (6).
- G6, fields one plugin adds to another plugin's object (2026-11-22). A
  plugin object may declare the `resource` it serves; the engine installer
  turns other plugins' ADR 0012 `[[extensions.fields]]` for that resource
  into fields of the object in the extending plugin's namespace
  (`example.loyalty:tier`, origin `plugin`), with its read and write
  permissions. Text becomes text or long text by length, a choice a
  picklist. The fields follow the extending plugin: a `suspended` flag on
  the field leaves them out of every read, as deletion does, while records
  keep their values. Each workspace keeps the declarations
  (`plugin_extensions`, forced RLS), so a host object installed later gets
  the fields then. Follow-ups: retiring a removed plugin's fields after the
  ADR 0012 retention window (they stay out of service until then), and
  carrying the declaration's classification once ADR 0012 declares a
  purpose. Contacts' resource mapping came with slice 2.
- G7, text lists (2026-11-21). A `text_list` field type holds up to 50
  distinct values of up to 80 characters as a JSON array: values are
  trimmed, and those that differ only in case keep the first spelling. It
  is always indexed per value through the record index, without case, so
  `INCLUDES` and `EXCLUDES` filter it in queries and formulas; it takes no
  options and is never unique. Manifests may declare it, devices and the
  assistant read it, and the web form edits it as chips, one per value
  (2026-11-27: Enter adds one, a value may hold a comma, and a draft saved
  as comma-separated text still restores).
  Device builds from before this change cannot read an object that has a
  text list field, as with any new field type.
- G9, field governance metadata (2026-11-21). Every engine field may
  declare `governance`: a `data_classification` (`public`, `internal`,
  `personal` or `sensitive`; unclassified when left out), a `purpose`, a
  positive `retention_days` and `encrypted`, through the field API and in
  manifests, with Contacts' rules: a classified field that is not public
  states its purpose, and a sensitive one is declared encrypted. Both
  stores keep them as one JSON document (`field_definitions.governance`).
  Engine fields may be unclassified where Contacts' fields always carry a
  classification (`personal` by default); the migrator (G4) copies each
  field's classification as it is. They stay declarations: nothing
  enforces retention or encryption, and device replicas do not carry them.
  Follow-up: the Object Manager does not show or edit them yet; the field
  API does.
- G10, customising one object (2026-11-21). Object permissions gain a
  `customise` flag, granted per role like the others (both stores keep it
  on `object_permissions`). It lets the role's members add, change and
  retire the object's workspace fields, validation rules, quick actions
  and automations without `objects.manage`, which still implies it on
  every object. It grants nothing on records, and no record grant implies
  it. Field permissions, a plugin field's allowlist and automations that
  write outside the object (creating records elsewhere, updating related
  records) stay with `objects.manage`, as do object settings and
  permissions. The Object
  Manager's access table has a Customise column. Follow-up: the Object
  Manager itself is shown only to members with `objects.manage`, so a
  customiser works through the objects API until it opens to them.
- G18, optional dependencies (2026-11-21). A manifest may declare
  `optional_dependencies`, plugin ids with a version range, which may not
  be the plugin itself or one of its dependencies. A related-to field may
  then name those plugins' objects in its allowlist; a lookup may not,
  since it has one target and could not work without it. Each such entry
  is kept in a tenant-scoped table with forced row-level security
  (`field_allowlist_offers`) and joins the field when the named object is
  active, at install or when its plugin is enabled, including on
  installations that already exist. Joining is an ordinary field change,
  so the declaring plugin's related actions are offered as for any new
  entry. An entry joins once: an administrator's removal sticks through
  re-enabling and upgrades. A full allowlist leaves it waiting until an administrator makes room. Activities
  names Sales' opportunity in Related to and lead in Who; Contacts' Person
  and Organisation follow with §7.

## Context

Contacts (`platform.contacts`) is the last first-party capability with its
own typed storage. Everything built since ADR 0015 (sharing, the query
language, validation rules, automations, quick actions, related lists, the
Activity timeline, field history with change sources, global search, bulk
jobs, API clients, change data capture and device replicas) works on engine
objects only. People and organisations get none of it, and ADR 0033 had to
leave Activities' *Who* field pointing at workspace objects, because Person
is not an engine object.

### What Contacts is today

**Records.** Two record kinds in `p_contacts` (PostgreSQL) and in
`p_contacts_*` tables in each workspace file (SQLite):

| Kind | Public ID | Own fields | Other columns |
| --- | --- | --- | --- |
| Person (`people`) | `per…` | `full_name` (name, 1 to 240 characters), `email` (up to 320), `telephone` (not validated), `organisation_id` (foreign key to an organisation), `tags` (free-form `text[]`, no limits) | `custom_fields jsonb`, `extensions jsonb`, `version`, `archived_at`, `deleted_at`, `created_*`, `updated_*`, `touched_at`, `name_key`, `email_key` |
| Organisation (`organisations`) | `org…` | `name` (1 to 240), `email`, `telephone` | the same, without tags or a parent |

Public IDs use the platform format (`platform_id`, 18 characters) from
per-workspace counters in `p_contacts.public_id_counters`; the prefixes are
registered in the kernel's `id_prefix_registry`. Records have no owner.

**Supporting tables.** `custom_field_definitions` (per workspace and
target: `__c` API name, label, type, required, unique, indexed, options,
`validation_schema` limited to `min_length`/`max_length` and
`minimum`/`maximum`, `data_classification`, `purpose`, `retention_days`,
`encrypted`, and an active → disabled → archived lifecycle), `list_cursors`
(keyset cursors, cleaned by a job), and `activity`, the change timeline
built by the worker consumer `platform.contacts.activity-timeline-v1` from
the plugin's own events (event id, action, version, actor, time; never
values). Name and email search keys are computed in Rust (migration 0007).
All tables are tenant-first with forced RLS and a restrictive
`app.plugin_id = 'platform.contacts'` policy (migration 0005).

Custom field types are `text`, `textarea`, `email`, `phone`, `number`,
`boolean`, `date`, `datetime`, `select`, `multi_select` and `json`.

**Extensions (ADR 0012).** Other plugins add simple fields (`text`,
`number`, `boolean`, `date`, `choice`) to `platform.contacts.person` and
`platform.contacts.organisation`. Values live in `extensions` keyed by
plugin and then field key, each field with its own read and write
permission; the kernel extension service validates every write and
Contacts applies it in its transaction. The loyalty fixture is the
reference extender.

**Behaviour.** Create, update (whole-record `PUT` with `expected_version`),
archive, delete to the recycle bin and undelete; a purge job removes
records 15 days after deletion and unlinks people from purged
organisations as a system change. Lists filter by name (substring of the
name key), email (exact, case-insensitive), organisation, extension field
and status (`active`, `archived`, `all`, `deleted`), sorted by name,
creation or update.

**Permissions.** `contacts.people.read|write`,
`contacts.organisations.read|write`, `contacts.settings.manage` (custom
field definitions), and `contacts.people.custom-fields.read` /
`contacts.organisations.custom-fields.read`. Write covers create, update,
archive and delete of any record. The two custom-field permissions are
checked only by the web app (`apps/web/src/contacts`); the API returns
custom fields to every reader.

**Events.** Fourteen `platform.contacts.*.v1` types: person and
organisation `-created`, `-updated`, `-archived`, `-deleted`,
`-undeleted`, and custom-field definition `-created`, `-updated`,
`-disabled`, `-archived`. Payloads carry only the public ID (or the
definition id and target) and the version. Audit entries name the action
and never values.

**API.** `/api/v1/workspaces/{id}/contacts/people` and
`.../organisations` (list, create, get, `PUT`, `DELETE`, `/archive`,
`/undelete`, `PATCH /extensions`, `GET /activity`),
`.../contacts/custom-fields` (create, list per target, get, update,
`/disable`, `/archive`), and the prototype
`.../odata/contacts/people` with its `$metadata`.

**UI.** Hand-written React pages in `apps/web/src/contacts` (people and
organisation directories, person and organisation detail, person form)
driven by the plugin's page and resource metadata (`plugins/contacts/ui`),
with ADR 0012 field zones on the person pages and workspace
customisation overlays (ADR 0011 §4). The shell imports these pages
directly.

**Devices.** Contacts does not reach phones. Device replicas (ADR 0024)
carry engine objects only, so no Contacts data is synced today.

**Tests.** The store conformance suite runs on both adapters
(`plugins/contacts/backend/tests`); `scripts/test-contacts-api.sh`,
`scripts/test-plugin-extensions-acceptance.sh`,
`scripts/test-plugin-lifecycle-acceptance.sh`,
`apps/worker/tests/contacts_worker_postgres.rs`,
`tests/security/tenant_isolation.sql` and `tests/contacts-metadata` cover
the API, extensions, lifecycle, worker and isolation, and
`scripts/test-contacts-migration-acceptance.sh` runs the v1 journey on a
workspace before and after it moves to the engine, and after a rollback.

**Found while investigating.** PostgreSQL migration 0004 limits
`p_contacts.activity.action` to `created`, `updated` and `archived`, but
the worker also writes `deleted` and `undeleted` (the SQLite table has no
such check). Those inserts fail as retryable on PostgreSQL. This is a
separate defect to fix on the current store; the migration in §2 must not
depend on those rows existing.

## Decision

Contacts moves onto the object engine. People and organisations become
plugin-declared engine objects; existing data is copied per workspace by a
verified, restartable, reversible migration; the public REST API and events
stay as a thin compatibility layer for a deprecation period; the UI becomes
the generic engine pages. Afterwards the plugin owns metadata and a little
translation code, and no tables.

### 1. Target model

Contacts declares two objects through `[[objects]]` in its manifest. Their
key prefixes stay `per` and `org`, which ADR 0015 §3 already names as the
plugin prefixes, so every existing public ID stays valid.

| Object | Label / plural | `name_label` | Prefix | Sharing | History |
| --- | --- | --- | --- | --- | --- |
| `platform.contacts:person` | Person / People | Name | `per` | `read_write` | tracked |
| `platform.contacts:organisation` | Organisation / Organisations | Name | `org` | `read_write` | tracked |

`read_write` is the starting value because it matches today: every member
with object access sees and edits every record. Workspaces may tighten it
afterwards (ADR 0033 §2).

Fields (API names `platform.contacts:<name>`):

| Object | Field | Type | Flags |
| --- | --- | --- | --- |
| Person | `first_name` | text | `max_length` 120, history tracked |
| Person | `last_name` | text | required, `max_length` 120, history tracked |
| Person | standard `name` | composed from `first_name` and `last_name` (gap G17) | searchable, as every name |
| Person | `email` | email | indexed, searchable, `max_length` 320 (see gap G8) |
| Person | `telephone` | phone | searchable |
| Person | `organisation` | lookup to `platform.contacts:organisation` | `delete_behaviour = "clear"`, history tracked |
| Person | `tags` | text list (gap G7) | indexed |
| Organisation | standard `name` | (name) | searchable |
| Organisation | `email` | email | indexed, searchable |
| Organisation | `telephone` | phone | searchable |

The person → organisation relation is an ordinary lookup, so the
organisation page gets a People related list (ADR 0028) and the query
language traverses it (`platform.contacts:organisation.name`).

**Person's name is split now.** Person gains `first_name` and `last_name`,
and its standard name is composed from them (G17): the first name, a
space and the last name, or the last name alone. Members edit the two
parts and never the name itself, which stays the field that search, lookups,
list titles and the query language use, so nothing that reads a record's
name changes. Last name is required, as a person always has a name today.

The migration splits each `full_name` by one rule, also used by the v1 API
(§3) for writes that send `full_name`: trim and collapse runs of white space
to one space; a name of one word becomes the last name with no first name;
otherwise the last word is the last name and everything before it the first
name. The rule is wrong for some names ("Ludwig van Beethoven", names
written family name first), so the dry run lists every name of three or
more words, and administrators may correct the parts through the current
API before cutover or on the engine afterwards. It does not block the
migration. A part longer than 120 characters does block it, as do the
other refusals in §2.

#### Engine gaps

The engine cannot yet express everything Contacts does. Each gap is either
engine work that ships first (slice 1) or an accepted behaviour change.

| # | Gap | Plan |
| --- | --- | --- |
| G1 | **Archiving.** `records.archived_at` exists, but the engine has no archive operation, list filter or event. | Engine first: archive and unarchive operations (an edit, needing edit access), `status=archived` and `status=all` on lists, `archived_at` in the query language, `platform.objects.record-archived.v1` and `-unarchived.v1`, and a lifecycle entry in history. Unarchive is new for Contacts. |
| G2 | **Recycle-bin purge.** Engine records in the bin stay forever; Contacts purges after 15 days (ADR 0014 §5). | Engine first: a per-workspace purge job with the same 15-day window and batch audit, removing pivots, history and change-log rows with the record. |
| G3 | **Restoring cleared lookups.** Deleting an engine record clears lookups to it at once, as members' edits, and undelete does not put them back. Contacts keeps the people → organisation link until the purge. | Engine first: undeleting a record restores the lookup values its deletion cleared, where the referencing record has not changed that field since (Salesforce behaviour). Accepted change: the clear itself, which moves each person's version and emits `person-updated` when their organisation is deleted. |
| G4 | **Importing with preserved identity.** The engine keeps an assigned id only from the device range (ADR 0031), stamps the caller and now, starts version 1, and runs validation rules and automations. | Engine first: a kernel-only *migrator* caller (like `ObjectCaller::plugin_installer`, never reachable from a request) that writes a record with a given server-range public id and internal id, stamps, version, archive and delete state and owner; writes the change log but no per-record outbox events, runs no automations or validation rules, and leaves one audit entry per batch; raises the object's `record_sequence` to at least the source counter; and appends backdated history entries with a `system` source. |
| G5 | **Field-level permissions.** Extension fields have their own read and write permissions, enforced by the kernel; the engine has none (#174). | Engine first: a field may name a `read_permission` and `write_permission` (permission ids); without them a field is hidden from reads, queries, search results, history, replicas and the change feed, and refused on writes. Role-based field-level security (#174) can build on the same check later. |
| G6 | **Fields one plugin adds to another plugin's object.** ADR 0033 §2 lets a plugin declare fields only on its own objects. | Engine first: the installer accepts ADR 0012 `[[extensions.fields]]` whose host resource maps to an engine object (§2), creating fields in the extending plugin's namespace (`example.loyalty:tier`, origin `plugin`, owner the extender), suspended with the extender, kept on removal for the ADR 0012 retention window, then retired. Extension types map to `text`, `number`, `boolean`, `date` and `picklist`. |
| G7 | **Free-form tags.** A multi-select picklist needs a fixed option list (at most 200) that only the plugin may change on a plugin field. | Engine first: a domain-neutral *text list* field type: up to 50 distinct values of up to 80 characters, compared without case, indexed per value for `INCLUDES` filters. The dry run reports tags beyond those limits. |
| G8 | **Long email addresses.** Engine email values are limited to 255 characters; Contacts allows 320. | Engine first: let email fields declare `max_length` up to 320. |
| G9 | **Field governance metadata.** Custom fields carry `data_classification`, `purpose`, `retention_days` and `encrypted`; Contacts requires a purpose for non-public fields and `encrypted` for sensitive ones. Engine fields carry none of this. | Engine first: the same four properties, with the same rules, on every engine field (domain-neutral; every object benefits). They stay declarations, as today: nothing enforces retention or encryption yet. |
| G10 | **Customising one object.** `contacts.settings.manage` lets a role manage Contacts' custom fields only; the engine needs `objects.manage`, which covers every object. | Engine first: an object permission flag `customise` (add, change and retire `custom` fields, validation rules, quick actions and automations on that object), granted per role like the other flags. `objects.manage` keeps implying it. |
| G11 | **Keeping plugin objects dormant.** Installing a plugin's objects resumes them when the plugin is enabled. Contacts' objects must exist but stay out of service until a workspace is migrated. | Engine first: an object a manifest marks `dormant = true` is installed suspended, and only its plugin's explicit resume (the cutover, §3) brings it into service. |
| G12 | **Substring name search.** Contacts' `search` matches anywhere in the name; engine global search matches term prefixes. | No gap: the compatibility list maps `search` to `name LIKE '%…%'` in the query language, which scans one object in one workspace (ADR 0015 consequences). Global search in the shell uses prefixes, as for every object. |
| G13 | **JSON custom fields.** The engine has no JSON type. | Accepted change: a `json` custom field becomes a `custom:` long-text field holding the canonical JSON text. The compatibility API parses it back, so v1 clients see no change; the engine API and pages show text. |
| G14 | **Disabled custom fields.** The engine's field lifecycle is active or deleted (retired, values kept). | Accepted change: disabled and archived definitions become retired fields. Their values stay in the record document, hidden as today's archived values are; a disabled field can no longer be read back. |
| G15 | **Formula fields in manifests.** Not declarable (roadmap). | Not needed: Contacts declares none. |
| G17 | **A name composed from fields.** An engine object's name is a stored field that members write directly. | Engine first: an object may declare `name_from` (two or three of its own text fields and a separator). The engine then computes the name on every write from those fields, refuses writes to the name itself (`objects.name_composed`), and recomputes every record's name in a batch job when the declaration changes. The name stays a stored, indexed, searchable column, so reads do not change. |
| G18 | **Starting allowlist values for an optional plugin's objects.** A manifest may name only objects of plugins it depends on (ADR 0033 §2), and an upgrade never overwrites an installed allowlist. | Engine first: a manifest may declare `optional_dependencies` (plugin ids with a version range). A related-to field may then list objects of those plugins in its starting allowlist (a lookup cannot: it has one target). Such an entry is added to the field when the named object first becomes active in the workspace, including on installations that already exist, and is tracked like an offered related action (ADR 0033 §2): added once per field, never re-added after an administrator removes it, and never required for the field to work. An optional dependency grants nothing; it only allows naming. |
| G16 | **Workspace page layouts.** Contacts pages carry field zones and published customisation overlays; generic engine pages have no layouts yet. | Handled by the UI slice (§3): a workspace with published overlays or arranged field zones keeps the Contacts pages until the engine has record layouts. |

Unique custom fields compare without case in the engine (ADR 0015 §2);
Contacts compares exact JSON values. The dry run reports values that
collide under the engine rule and the unique fields whose type the engine
cannot make unique (only text, email, phone, URL and number can be); both
block the migration until an administrator resolves them through the
current API.

### 2. Data migration

A kernel migration tool, `contacts-to-engine`, runs per workspace on both
stores. It is kernel code because it reads the Contacts tables and writes
engine tables through the G4 migrator caller; it runs in the Contacts
execution context for reads and the engine context for writes, with
`app.tenant_id` set transaction-locally, so forced RLS and the restrictive
plugin policies apply as for any other code. It is exposed as an
administrator operation (`POST .../contacts/migration` with `dry_run`,
`start`, `status`, `rollback`), needing `platform.plugins.manage`, and in
the admin CLI.

#### What is copied

| Source | Target |
| --- | --- |
| `people.id`, `public_id`; `organisations.id`, `public_id` | the engine record's internal and public id, unchanged |
| `full_name` | `first_name` and `last_name`, split by the rule in §1; the standard name is composed from them |
| `name` (organisation) | the standard `name` |
| `email`, `telephone`, `organisation_id`, `tags` | the plugin fields of §1; the lookup by internal id |
| `version`, `created_at`, `created_by`, `updated_at`, `updated_by`, `touched_at` | the same standard columns, unchanged |
| `archived_at`, `deleted_at` | the same; recycle-bin records stay in the bin with their deletion time, so the G2 purge keeps the 15-day window |
| (no owner) | `owner_id` = `created_by` when that user is still a workspace member, otherwise no owner; the dry run counts records left without an owner |
| `public_id_counters` | `record_sequence` of each object, raised to at least the counter |
| `custom_field_definitions` | `custom:` fields on the plugin objects: `foo__c` becomes `custom:foo` (ADR 0015 §3, #153), keeping the definition id as the field id, label, description, required, unique, indexed, options and the G9 governance properties; `validation_schema` limits become `max_length` where the type has one, and workspace validation rules otherwise (`LEN(custom:foo) >= 3`, `custom:size <= 10`) |
| `custom_fields` values | the record document under the new API names |
| `extensions` values | the record document under the extender's field API names (`example.loyalty:tier`), the fields created first by the G6 installer |
| `activity` | backdated history entries (G4): `created`, `deleted` and `undeleted` as lifecycle entries, `updated` as a change with no field values ("details not recorded"), `archived` as a change of `archived_at`; actor and time kept, source `system` |

Custom field types map `text` → text (long text when any value or the
declared `max_length` exceeds 255), `textarea` → long text, `email`,
`phone`, `number` (scale from the data, at most 8, rounding reported),
`boolean` and `date` → the same, `datetime` → date-time, `select` →
picklist, `multi_select` → multi-select picklist, `json` → long text (G13).

**Extension fields become the extending plugin's engine fields** (G6),
rather than workspace `custom:` fields or a side store. ADR 0012 §3
already keeps simple extension values with the host record, under the
host's tenancy, version and audit; on the engine that is simply a field in
the extender's namespace on the host object, with its own permissions
(G5) and the extender's lifecycle. Extending plugins change nothing:
Contacts' manifest maps its resource ids `platform.contacts.person` and
`platform.contacts.organisation` to the two objects, and the kernel
extension service resolves declarations and writes through the engine.
Values that ADR 0012 keeps in the extender's own tables are untouched.

Audit entries and outbox events already written stay where they are; the
migration does not rewrite evidence.

#### How it runs

1. **Dry run.** Reads everything, writes nothing, and reports per object:
   record counts by state, the field mapping, every value the engine would
   refuse (phone format on `telephone`, which Contacts never validated;
   lengths; tags beyond G7's limits; case-insensitive unique collisions;
   unique fields of non-unique types), roles whose grants change shape
   (§4), published page customisations (G16), and an estimated duration.
   Any refusal blocks the start until fixed through the current API.
2. **Copy while live.** Batches of 1,000 records in id order, organisations
   before people, each batch one engine transaction that inserts or
   replaces by id and records a checkpoint in a Contacts-owned migration
   state row (`p_contacts.engine_migration`, one per workspace: phase,
   checkpoint, cutover time, rollback deadline, checksums). The copy is
   idempotent and restartable: rerunning skips records whose checksum
   already matches and continues after the checkpoint.
3. **Catch up.** Repeated passes copy records whose `touched_at` moved
   since the previous pass and remove engine records whose source was
   purged, until a pass finds fewer than 100 changes. Custom-field
   definition changes do not touch records, so every pass also compares
   each definition (type, label, required, unique, indexed, options,
   validation, governance properties, lifecycle state) with its engine
   field and re-applies any that differ, before copying records.
4. **Freeze and cut over.** Contacts writes for the workspace, including
   custom-field definition and settings writes, answer `503
   contacts.migrating` with `Retry-After`; reads continue from the old
   store. A final catch-up pass and the verification run, roles receive
   their §4 object permissions, the dormant objects are resumed (G11), and
   the phase becomes `engine`, as ordered, repeatable steps on both
   stores, like the ADR 0033 §2 install. Only Contacts writes in that workspace
   pause, normally for seconds; the dry run's estimate decides whether a
   workspace needs a scheduled window.
5. **Verify.** Counts per object and state must match, and a per-record
   checksum over a canonical form (ids, name, every field value, stamps,
   version, states, owner rule; for people, the normalised `full_name`
   against the composed name) computed by the same Rust code on both
   sides must agree, as must an aggregate digest over the sorted ids. The
   same applies to definitions: a per-definition checksum over the
   canonical metadata listed in step 3 must match its engine field.
   Verification failing leaves the phase unchanged and writes unfrozen.

#### Reversal

For 30 days after cutover (the ADR 0012 retention window) an administrator
may roll a workspace back. The tool freezes writes, copies engine records
touched since cutover back to the old tables (new records keep their ids;
the old counters are raised past them), marks records deleted or purged
on the engine as deleted and deletes for good those purged there, writes
back the definitions of `custom:` fields whose type maps back, including
those added since cutover, suspends the objects again
and sets the phase back to `legacy`. A rollback that would lose data (a
field type with no Contacts equivalent, or values in fields added by
extenders after cutover) is refused with a report unless the administrator
accepts the listed losses. History, shares and owners created on the
engine are kept with the suspended objects, so migrating again later picks
them up. The old store is never written after cutover except by a rollback,
and the old activity consumer keeps projecting the compatibility events
(§3), so a rolled-back workspace keeps a complete timeline. After the
window the workspace's old rows are deleted (slice 7).

### 3. Compatibility

**The REST API and events stay as v1 over the engine, deprecated, rather
than being versioned.** A v2 would only repeat the engine's own record API,
which is the API new clients should use; keeping v1 working unchanged lets
existing integrations move on their own schedule.

- **REST.** After cutover the Contacts routes serve the engine: the
  plugin's handlers call the object service as the member (so object
  permissions, sharing, field permissions, validation rules and automations
  apply), translate field names (`full_name`, `custom_fields.foo__c`,
  `organisation_id`), turn a whole-record `PUT` into a full update, map
  `status` and sorts onto engine lists and the query language, serve
  `/activity` from the engine's record activity (ADR 0017, "Record
  activity"; slice 4 below), and map engine error codes to
  the existing Contacts codes. List cursors issued before cutover answer
  `400 contacts.cursor_invalid`, and clients start again. The custom-field
  routes manage `custom:` fields on the plugin objects under the G10
  `customise` flag. Responses carry `Deprecation` and `Sunset` headers
  once the compatibility layer ships.
- **Events.** Engine events are the source of truth for migrated
  workspaces. A Contacts worker consumer translates
  `platform.objects.record-*.v1`, `-archived.v1` and field events for its
  two objects into the same fourteen `platform.contacts.*.v1` types, with
  the same payloads (public ID and version), the engine event as causation
  and the same correlation and actor. It writes through the outbox in its
  own transaction, so delivery stays at least once and ordered per record.
- **Deprecation timeline.** Removed no earlier than **six months after the compatibility
  layer ships and not before the platform's 0.3 contract**: the v1 Contacts
  routes, the prototype OData endpoint, and the `platform.contacts.*.v1`
  events, which consumers replace with `platform.objects.*` events
  filtered by object. The removal is a Contacts major version. Until then
  the plugin stays in the `0.1` line so extenders' `>=0.1.0,<0.2.0`
  dependency ranges keep working.

**The UI becomes the generic engine pages.** Contacts keeps no custom pages
over engine data: the object home, record page and form of ADR 0011 §3
(`apps/web/src/objects`) already serve plugin objects, and keeping custom
pages would mean maintaining a second set of record screens forever. For a
migrated workspace the navigation entries come from the objects
(`in_navigation`), People and Organisations open the generic pages, and the
person page gets sharing, history, related lists, quick actions and the
Activity timeline. A workspace with published customisation overlays or
arranged field zones on Contacts pages (G16) keeps the Contacts pages,
working through the compatibility API, until engine record layouts exist;
the dry run lists such workspaces. Once no workspace needs them, the
Contacts pages and the shell's direct imports of them are removed, which
also puts the shell back on contribution-only navigation.

### 4. Permissions

At cutover each role's Contacts permissions become object permissions on
the two objects, so nobody loses or gains record access:

| Contacts permission | Object permission on the matching object |
| --- | --- |
| `contacts.people.read` | Person: read |
| `contacts.people.write` | Person: read, create, edit, delete, view all, modify all |
| `contacts.organisations.read` | Organisation: read |
| `contacts.organisations.write` | Organisation: read, create, edit, delete, view all, modify all |
| `contacts.settings.manage` | both: `customise` (G10); the v1 definition routes also need read access to the object's records |
| `contacts.people.custom-fields.read` | read permission of Person's `custom:` fields (G5) |
| `contacts.organisations.custom-fields.read` | read permission of Organisation's `custom:` fields (G5) |

- Writers need *modify all* because ADR 0016 §1 lets only owners, the
  hierarchy above them and modify-all holders delete, while Contacts lets
  every writer delete any record. With the `read_write` model this
  reproduces today exactly. It also lets writers manage shares and transfer
  owners, which do not exist today; the dry run names these roles. A
  workspace that later tightens the sharing model must review these grants,
  which the Object Manager will point out.
- A role with write but not read gains read, because engine edit implies
  read; the dry run lists such roles.
- The custom-field read permissions become server-enforced. Today only the
  web app hides custom fields, so API callers without them lose API access
  to custom field values; the dry run lists such roles.
- Extension fields keep their own permissions through G5.
- After cutover the `contacts.*` permissions no longer decide anything in
  that workspace; role screens mark them as replaced. They leave the
  manifest when the compatibility layer is removed.
- The `contacts.basic` entitlement still decides whether the workspace may
  enable the plugin (ADR 0006); it never becomes a permission.

### 5. Plugin boundary

After a workspace is migrated, the Contacts plugin owns:

- its manifest: the two objects and their fields, the resource-to-object
  mapping for extenders, navigation, permissions during deprecation, and
  the dormant flag;
- the compatibility REST handlers and the event-translating consumer, both
  calling only the engine and the outbox, as any plugin may;
- no tables.

Applied migrations are history, so `plugins/contacts/migrations` keeps
0001 to 0009 and gains a final migration (and a SQLite tenant step) that
drops the `p_contacts` tables once no workspace is in `legacy` phase or inside its
rollback window. The `per` and `org` rows in `id_prefix_registry` stay,
because the prefixes remain Contacts'. Retiring the old tables, the `ContactsStore` port, both
adapters, the conformance suite and the purge and cursor jobs is slice 7,
a later release. When the compatibility layer is removed too, Contacts
becomes a manifest-only plugin like Activities, with
`capabilities.database = false`.

### 6. Devices

Contacts reaches no device today. Once a workspace is migrated, people and
organisations sync to phones as ordinary engine replicas (ADR 0024): pulled
from the change log under sharing and field permissions, pushed as
composite requests, created offline with device-range ids (ADR 0031) under
`per` and `org`, and dropped from the device by the revocation set when
access is lost. The migrator's change-log entries (G4) let replicas and
change-feed clients pick up migrated records without per-record events. A
device's contacts-import capability (ADR 0024 §6) targets
`platform.contacts:person`.

### 7. Activities follow-up

Activities declares Contacts as an optional dependency (G18) and names
`platform.contacts:person` in *Who* and both Contacts objects in *Related
to*. Activities still works without Contacts. When a workspace's Contacts
objects come into service at cutover, those entries are added to the two
fields once, which also gives people and organisations Log a call and the
Activity timeline. An administrator who removes them keeps them removed.
The cutover's completion report says what was added.

### 8. Delivery slices

Each slice ships alone and can be reverted without touching data written
by earlier slices.

1. **Engine gaps** G1 to G11, G17 and G18, each its own change with both stores, the
   API and conformance tests. They serve every object and change nothing
   for Contacts.
2. **Dual definitions.** Contacts' manifest declares the two dormant
   objects and the resource mapping; installing creates them suspended and
   empty in every workspace. Reverting the manifest leaves suspended, empty
   definitions.
3. **Migration tool** with dry run, copy, catch-up, verification and
   rollback, on both stores, and acceptance runs on fixture workspaces. The
   cutover step is present but refused until slice 5.
4. **Compatibility layer.** The v1 REST handlers over the engine and the
   event translator, exercised by running `scripts/test-contacts-api.sh`
   and the extension and lifecycle acceptance scripts against a migrated
   workspace. Not reachable in production until slice 5.
5. **Per-workspace cutover.** The phase flag decides which store serves a
   workspace; cutover and rollback become available to administrators.
   Off by default; rolled out workspace by workspace.
6. **UI.** Generic engine pages for migrated workspaces without page
   customisations, Activities' optional dependency of §7, and the removal of the
   Contacts pages once no workspace needs them (G16).
7. **Retire the typed store** after every workspace has passed its rollback
   window: delete old rows per workspace, then a release drops the tables,
   the store port, the adapters and the old jobs. Removing the v1 routes and
   events follows the §3 timeline.

### 9. Alternatives considered

- **Keep typed storage forever.** No migration risk, but every engine
  service stays unavailable to the most used objects or has to be rebuilt
  for one store on two backends, Activities cannot point at people, and
  two storage models live on indefinitely. Rejected; ADR 0015 §6 already
  made the engine the default.
- **Big-bang migration** of every workspace in one release. Simpler code,
  but one failure blocks every workspace, a rollback is all or nothing, and
  large workspaces force downtime on everyone. Rejected for per-workspace
  phases.
- **A sync bridge** keeping both stores current in both directions. It
  avoids a cutover, but it needs conflict resolution between two version
  counters, duplicates every event, makes "which store is right" a
  permanent question, and keeps the typed store alive. Rejected; the
  one-way copy with a bounded reverse copy gives reversibility without it.
- **Workspace `custom:` fields for extension values.** Simpler for the
  engine, but it hands another plugin's fields to the workspace, loses
  their permissions and their removal lifecycle, and breaks ADR 0012.
  Rejected for G6.
- **Versioning the Contacts API as v2.** It would duplicate the engine's
  record API. Rejected for a deprecated v1 over the engine.

### 10. Risks and consequences

- **Engine work comes first.** Eleven gaps must ship before any data
  moves; most are small, but G4 (the migrator), G5 (field permissions) and
  G6 (cross-plugin fields) touch security-relevant paths and need careful
  review and tests, including forced RLS and evidence checks.
- **The migrator is a powerful caller.** It writes ids, stamps and states
  no member can. It must stay kernel-only, workspace-scoped, audited per
  batch, and unreachable from requests and plugins.
- **Behaviour changes** that members and integrations will notice: an
  owner on every record, deleting an organisation clears its people's link
  as an edit (restored on undelete, G3), stricter phone validation,
  case-insensitive uniqueness, JSON custom fields as text in the engine
  API, disabled custom fields no longer readable, server-enforced
  custom-field read permissions, and invalidated list cursors at cutover.
- **Performance.** Contacts lists used typed columns; engine lists use the
  record table and pivots. `name`, `email` and `tags` are indexed, and a
  substring name search scans one object in one workspace. The migration
  acceptance runs include the 10,000-record measurement of ADR 0024 and
  the plans in `tests/performance` on engine tables.
- **Two paths during deprecation.** Until slice 7 both stores exist and
  the compatibility layer must be tested on both phases; the acceptance
  scripts run against a legacy and a migrated workspace.
- **Gains.** Once migrated, people and organisations get sharing, the
  query language, validation rules, automations, quick actions, related
  lists, the Activity timeline, history with sources, global search,
  reports, bulk jobs and API clients, change data capture and device sync,
  and the platform has one storage model.

## Open questions

None. The review settled the first four questions and the product owner
confirmed the rollback window and deprecation on 2026-11-27 (see Status).
