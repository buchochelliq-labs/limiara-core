# 0017: Field history tracking

## Status

Accepted (2026-10-11). Builds on ADR 0015 and ADR 0016. Archived issue 311, part of
epic #125. Implemented in migration 0017, the engine's `track` and
`record_history`, `GET .../records/{id}/history` and the record page's
History section. "Record activity" below adds a per-write activity log.

## Context

Salesforce field history tracking keeps the old and new value of up to 20
fields per object, for 18 to 24 months, with longer retention sold
separately as Field Audit Trail. History is a separate store that is written
after the change and queried on its own.

Limiara already writes an audit row and an outbox event in the same
transaction as every engine change. Those carry names, never values, so
they can be routed and retained without holding personal data (ADR 0015
section 5). Field history needs the values, so it cannot reuse them as they
are, but it can follow the same discipline.

## Decision

1. **Opt in per object, then per field.** An object's `track_history` keeps
   its records' lifecycle (created, moved to the recycle bin, restored),
   name and owner changes. Each field's `track_history` adds its old and new
   values. Field flags have no effect while the object does not track
   history. There is no limit on the number of tracked fields.
2. **Written in the same transaction as the change.** The engine writes
   `record_history` rows alongside the record, its pivots, its audit row and
   its event, so history can never disagree with the record. Lookup values
   cleared because their target was deleted are recorded on the referencing
   record.
3. **Values live only in history.** Events and audit still carry no values.
   `record_history` has forced row-level security and is append-only for the
   application role: `UPDATE`, `DELETE` and `TRUNCATE` are revoked on
   PostgreSQL. On SQLite the store only inserts.
4. **Read through the engine.** History is visible to callers who can see
   the record (ADR 0016), including records in the recycle bin. Entries of
   retired fields are hidden. Lookup values are named only when the caller
   can see the target. Field-level security (#174) will hide entries for
   fields the caller cannot read.
5. **Retention follows the record.** History rows are removed with their
   record when it is purged; nothing else deletes them. Per-workspace
   retention limits, export and archival to object storage are follow-ups
   recorded in the roadmap.

## Change source

Added for #233 (PostgreSQL migration 0040, SQLite tenant step
`0030_change_sources`). Every history entry and audit entry records what the
change came through, as a closed kind with an optional detail:
`{"kind": "device", "detail": "<device id>"}`. The kinds are `web`,
`api_client` (client id), `device` (device id), `automation` (API name),
`quick_action` (API name), `assistant` (`siri`, `gemini`), `import` (bulk job
id) and `system`. This is a section here rather than a new ADR because it
adds provenance to existing evidence without moving a platform boundary.

1. **Provenance only.** The source never changes authorization; it travels
   in `MutationContext` next to the correlation id and is written by the
   engine, so no plugin or caller can skip it.
2. **Set by the server, from what it verified.** The workspace API sets
   `web` for a browser session and `api_client` or `device` with the id
   behind the bearer token that authenticated the request. Automations name
   themselves for the saves they make (an after-save action; a before-save
   automation's values are part of the member's own save and carry its
   source), bulk job rows name their job as `import`, and plugin lifecycle
   changes are `system`. A device's replica records `device` for its own
   changes, and its command bridge names the signed-in device. No request
   header or body field names a source, so a client cannot claim to be an
   automation, an assistant or another client.
3. **Quick actions and assistants are reserved.** The web runs quick
   actions through the ordinary create and update routes, so those changes
   record `web`; recording `quick_action` needs a claim the server checks
   against the object's actions and is a follow-up. `assistant` will come
   only from a device's local assistant bridge (#232), never over HTTP. A
   device's push records `device` with the verified device id; a source
   the device kept locally (such as a quick action) is not sent, so nothing
   the device says widens what the server records.
   [ADR 0034](0034-assistant-bridge.md) §6 amends this for one case: a
   pushed operation may say it came from the assistant bridge, a claim that
   only adds the server's policy re-check. The server accepts it only on a
   request a device's token authenticated, records the source as
   `assistant` with the assistant's name, and keeps the verified device id
   as `device_id` in the audit entry (ADR 0034 slice 1).
4. **Details are ids and names, never free text.** A detail is at most 64
   plain ASCII characters. Audit metadata keeps the whole source; outbox
   events carry only its kind, so a device or client id is not routed with
   events.
5. **No backfill.** Entries written before migration 0040 have no source and
   read as `null`, shown as nothing in the History panel; the panel shows
   "via web app", "via device", "via automation …" and so on, as text.

## Record activity

Added for ADR 0035 slice 4 (PostgreSQL migration 0057, SQLite tenant step
`0047_record_activity`). History keeps what tracked fields held; it does
not say that a record was written when only untracked fields changed, and
no entry carries the record's version. A timeline that lists every write,
such as Contacts' v1 `/activity`, cannot be built from it. This is a
section here rather than a new ADR because it adds to the evidence history
already keeps without moving a platform boundary.

1. **One entry per write, on every object.** Each create, update, archive,
   unarchive, move to the recycle bin and restore writes one
   `record_activity` row in the same transaction, whatever the object and
   its fields track: what the write did (`created`, `updated`, `archived`,
   `unarchived`, `deleted`, `undeleted`), the version it left the record
   at, who made it, when, its correlation id and its source. A roll-up
   summary that changes its parent's value is an update of the parent.
2. **No field, no value.** An entry names no field, so whoever can read
   the record reads all of its activity, whatever fields they can read;
   values stay in history alone. Beside it, and in no answer, the row keeps
   the names of the changed fields that history did not record, from which
   ADR 0055 (§8) says whether a signed record changed without a trace. Like history, activity has forced
   row-level security, is append-only for the application role and goes
   with its record when the record is purged.
3. **Imported versions.** An imported history entry may carry the version
   it left the record at. One that names no field and carries a version is
   also that write's activity entry, under the same id, so a migration's
   catch-up skips both together. A version outside 1 to the record's
   version is refused (`records.import_version_invalid`).
4. **No backfill.** Writes before the migration have no activity. Records
   a migration copied earlier keep none for their past either; a copy made
   again brings it.
5. **Read through the engine.** `GET .../records/{id}/activity` lists
   entries newest version first, paged like history, for callers who can
   see the record, including records in the recycle bin.

## Alternatives considered

- **Deriving history from audit and events.** Would need values in audit
  and events, which would make every consumer and log a personal-data
  store.
- **Salesforce's 20-field limit.** It exists to bound storage in a shared
  multi-tenant table; Limiara's history is tenant-first indexed and opt-in,
  so the limit buys nothing.

## Consequences

- Administrators can track any number of fields, and history is exact
  because it commits with the change.
- History storage grows with tracked changes; a retention policy is needed
  before large workspaces track busy fields.
