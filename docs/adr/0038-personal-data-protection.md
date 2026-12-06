# 0038: Personal data protection

## Status

Proposed (2026-12-02). Builds on ADR 0015 (metadata-driven objects),
ADR 0016 (sharing), ADR 0017 (field history), ADR 0024 (the device
replica and "Encryption at rest"), ADR 0034 (the assistant bridge) and
ADR 0035 G5 (field read and write permissions) and G9 (field governance
metadata).

Decided by the product owner before design (2026-12-02):

- A member without the access a field's classification needs sees a
  masked value; members who may reveal it can, one record at a time, and
  every reveal is audited.
- Access is granted per classification level, through workspace
  permissions held by roles; a field's own read permission (G5) still
  applies on top.
- Encryption at rest for the most sensitive values is part of this work.
- Enforcement applies to existing classified fields as soon as it ships;
  workspace administrator roles are granted the new permissions so
  nothing breaks for them.

Decided by the product owner on review (2026-12-02):

- A record name composed from classified fields takes their highest
  classification and is masked wherever names appear (§3).
- Contacts classifies people's names `internal` by default and email and
  telephone `personal`; administrators may raise a plugin field's
  classification in their workspace, never lower it (§2).

## Context

Every engine field can already declare a `data_classification`
(`public`, `internal`, `personal`, `sensitive`), a purpose, a retention
period and an `encrypted` flag (ADR 0035 G9). They are declarations only:
nothing reads them. The one enforced control on a field's values is G5's
`read_permission`, which hides the field from members who lack it,
everywhere the engine answers: reads, lists, the query language, reports,
search, history, formulas, related lists, quick actions, device replicas
and the assistant.

Customer operations data is mostly personal data: names, email addresses,
telephone numbers, addresses, and sometimes far more sensitive values
(national identifiers, health or financial details). Most members need to
work with records without seeing every value on them, administrators need
to say once what a field holds and have that decide who sees it, and the
most sensitive values should not sit in the database, its backups or its
logs in clear text.

Salesforce covers this with Shield Platform Encryption, field-level
security and classification metadata that does not by itself enforce
anything. Limiara makes the classification the control.

## Decision

### 1. Classification decides the access a value needs

| Classification | To read the value | To reveal a masked value |
| --- | --- | --- |
| `public` | the record and the field, as today | — |
| `internal` | the record and the field, as today | — |
| `personal` | `data.personal.read` | `data.personal.reveal` |
| `sensitive` | `data.sensitive.read` | `data.sensitive.reveal` |

- The four permissions are kernel permissions in every workspace's
  catalog, granted to roles like any other. `read` implies `reveal`.
- They add to the field's G5 `read_permission`, object permissions and
  record sharing; they never replace them. A member who may not read the
  record or the field sees nothing of it, masked or not.
- A field without a classification is `internal`.
- Writing a classified field needs its read permission too: a member who
  may not see a value may not set it. A write that leaves the value as it
  was passes, so saving a record whose masked values were sent back
  unchanged is not refused (the engine compares with the stored value,
  not the masked one; see §3).

### 2. Who classifies

- Classifying a workspace field, changing its classification or its
  `encrypted` flag needs `objects.manage`. A role's `customise` grant
  (G10) does not cover it, as it does not cover G5 permissions.
- A plugin declares its own fields' classification in its manifest; it is
  fixed like the rest of the plugin's field, except that administrators
  may raise it in their workspace (never lower it below the manifest's),
  which is audited like any classification change.
- Contacts' manifest classifies `email` and `telephone` as `personal`, and
  `first_name` and `last_name` as `internal` (decided 2026-12-02), so
  members who can see a person can work with them by name (lists,
  lookups, search) without `data.personal.read`. A workspace that wants
  names protected raises `first_name` and `last_name` to `personal`, and
  the composed name follows them (§3).
- Every change of classification or of `encrypted` is audited, moves the
  workspace metadata version (devices refetch definitions) and is
  refused while it would leave values in the wrong form: a field becomes
  encrypted, or stops being encrypted, through the re-encryption job of
  §6, not in place.

### 3. Masking

A member who may reveal a value but not read it receives it masked, in
every place G5 would otherwise hide it, with the field present:

- The value is replaced by `{"masked": "<text>", "revealable": true}` in
  record JSON, lists, composite results and device sync. Clients show the
  text and a Reveal action. A member with neither read nor reveal gets
  `{"masked": "<text>", "revealable": false}`.
- The mask is chosen by the field type, never by the data's content:
  email `a•••@example.org`, telephone `•••• 4821` (the last four digits),
  text and long text `••••` with nothing kept, numbers, dates and
  booleans `••••`. `sensitive` values are always `••••`, with nothing
  kept, so masking them never needs their clear value.
- In the query language, list filters, sorts, grouping and reports a
  masked field behaves as a field the member does not have, as G5 does:
  filtering on a value is a way of reading it. Search does not match
  classified fields for a member who cannot read them (§7).
- Formulas and roll-ups that depend on a field the member cannot read are
  masked as `••••` too, computed with full access as today.
- **Record names.** A record's name may be classified like any field, and
  a name composed from fields (`name_from`, ADR 0035 G17) takes the
  highest classification among them: a person's name built from a
  `personal` first and last name is `personal`. A member who cannot read
  a record's name gets it masked (`••••`, never initials) wherever names
  appear: the record itself, lists, lookup values and the names in
  `related`, related lists, timeline entries, search results, history,
  quick action and assistant answers, and device replicas. The record
  stays reachable by its public id, which is never personal data. Search
  never matches a name a member cannot read (§7). Classifying the fields
  a name is composed from therefore re-classifies the name, and the
  change is audited and moves the metadata version like any other.
- Events, the outbox and audit carry public ids, never names, so they are
  unaffected.
- History entries of the field show masked old and new values. Change log
  entries keep naming the field, since they hold no values.
- Writes compare with the stored value: a masked value sent back where
  the member did not change it is treated as unchanged (§1).

### 4. Revealing

`POST /objects/{api_name}/records/{id}/reveal` with
`{"fields": [...], "reason": "..."}` returns the clear values of the
named fields on one record, for a member who holds the matching
`reveal` permission and can read the record and the fields (G5, sharing).

- The reason is required (at least 10 characters, at most 500) and kept.
- Every reveal writes an audit entry in the same transaction: who, which
  record, which fields (names, never values), the reason, the source and
  the request's correlation id. A reveal that is refused is audited too.
- The values are in that response only: nothing is stored that would let
  a later read return them, and clients drop them when the record page
  closes or after five minutes. Revealing again is another audited call.
- At most 20 fields per call, and a member's reveals are limited to 60 a
  minute per workspace; beyond that `429 data.reveal_limited`.
- Bulk reveal does not exist: exports (§8) are the only bulk path and have
  their own permission and audit.
- The device replica and the assistant never reveal (§9).

### 5. Encryption at rest

Values of `sensitive` fields, and of any field marked `encrypted`, are
encrypted by the engine before they are stored and decrypted only to
answer a member who may read them, or to compute a formula.

- **Envelope keys.** Each workspace has a data key (256 bits, AES-256-GCM),
  stored only wrapped by a key-encryption key that the server takes from
  its configured key provider: a cloud KMS in production, a key file for
  self-hosted installs, never the database. The data key is unwrapped in
  memory when a workspace's first protected value is needed and kept for
  at most 15 minutes.
- **Format.** A stored value is `{"$enc": "1.<key id>.<base64 nonce ‖
  ciphertext ‖ tag>"}` in the record's values. Each value has its own
  random 96-bit nonce. The associated data binds the value to its
  workspace, record, field and key id, so an encrypted value copied to
  another record or field fails to decrypt.
- **What is encrypted with it:** the value in the record, its history
  entries' old and new values and the record drafts' copies. Search
  terms, the typed index pivot and unique-value rows never hold an
  encrypted field's value; see below.
- **What an encrypted field cannot do.** It is not indexed, sorted,
  grouped, summarised by a roll-up or searched. It may be unique and
  filtered for equality only, through a blind index: a keyed SHA-256 hash (a message authentication code)
  of the normalised value under a separate per-workspace key, stored in
  the pivot instead of the value. Lookup fields and formula fields cannot
  be encrypted; a formula may read an encrypted field only if its own
  result is classified at least as high.
- **Rotation.** The key-encryption key rotates in the provider; the
  engine re-wraps data keys without touching values. A data key rotates
  by a background job (platform jobs) that re-encrypts a workspace's
  values in batches; reads accept every key that has not been retired.
- **Loss.** A workspace whose wrapped key cannot be unwrapped answers `503
  data.key_unavailable` for protected values and keeps serving the rest;
  nothing is ever written in clear text as a fallback.
- **Out of scope:** encrypting whole tables or columns (the database's own
  encryption at rest covers disks and backups), customer-managed keys per
  workspace (a later, entitlement-gated option: the key provider interface
  allows it), and searching inside encrypted text.

### 6. Changing what a field is

Turning encryption on or off for a field with values, or raising a field
to `sensitive`, starts a job that rewrites its values (and history and
drafts) in batches, with the field marked as converting: while it runs,
reads accept both forms and writes use the new one. The field's new
classification governs access from the moment it is saved. Lowering a
classification only narrows nothing; it never decrypts in place without
the job.

### 7. Search

Search terms are kept per field (the G5 follow-up). A member's search
matches only terms of fields they may read, so `personal` fields stay
searchable for members with `data.personal.read`. Encrypted fields have
no terms; their blind index serves exact lookups only (`email =
"..."`-style filters for members who may read the field).

### 8. Exports, bulk jobs, reports and the API

- Bulk exports carry classified values only for members who may read
  them, and need `data.export` besides; each export is audited with the
  fields it carried. Others get masked values.
- Reports, list views and the query API follow §3. A shared report that
  names a field a member cannot read fails for that member, as with G5.
- Imports and bulk updates write classified fields only for members who
  may read them (§1).
- API clients and service plugins act as their member or client and are
  masked the same way. Wasm and service plugins never receive decrypted
  `sensitive` values unless the acting member may read them; plugin
  runtime capabilities (ADR 0005) do not widen this.
- Events, the outbox and audit keep carrying names and ids, never values.
  Logs never contain values of classified fields; the engine's error
  messages name fields, never values.

### 9. Devices and the assistant

- A device replica stores values only as the member may read them:
  masked values arrive masked and stay masked offline. Replicas are
  already encrypted with SQLCipher (ADR 0024); `sensitive` values a member
  may read are synced, as they are needed offline, under that encryption.
- The device cannot reveal offline; reveal is a server call.
- The assistant bridge (ADR 0034) never exposes `sensitive` values, even
  to members who may read them, and never puts `personal` or `sensitive`
  values in OS indexes. `personal` values reach the assistant only for
  members who may read them, under the assistant policy's own field
  exclusions.

### 10. Rollout

- The permissions are added to every workspace's catalog and granted to
  roles that hold `objects.manage` and to the workspace owner role.
- Existing fields keep their classification, which becomes enforced:
  members of other roles see masked values for `personal` and `sensitive`
  fields until an administrator grants access. The release notes, the
  Object Manager and a one-time banner for administrators say so.
- Contacts: before cutover, Contacts' own store keeps its behaviour
  (masking applies once a workspace's people and organisations are on the
  engine, ADR 0035 slice 5). The migration carries each custom field's
  classification and `encrypted` flag, which the engine then enforces.
- Existing `sensitive` and `encrypted` values are encrypted by the job of
  §6 when the feature is turned on in a deployment; the readiness check
  waits for the key provider, not for the job.

## Alternatives considered

- **Hiding instead of masking (G5 alone).** Simpler, but members lose
  the knowledge that a value exists and support work becomes guesswork;
  decided against.
- **Per field per role (#174).** More flexible, but every new field would
  need configuring before it is safe; classification gives safe defaults.
  #174 remains a follow-up for exceptions.
- **Database-level column encryption (PostgreSQL's crypto functions).** Keys would live with
  the database or pass through SQL text, and SQLite could not match it.
  Engine-level envelope encryption works on both stores.
- **Deterministic encryption for searchability.** Leaks equality and
  frequency for every value; the blind index leaks equality only, for
  fields where an administrator chose uniqueness or equality filters.

## Consequences

- Classifying a field becomes a security decision, restricted to
  administrators and audited.
- Encrypted fields lose sorting, grouping, roll-ups, free-text search and
  range filters; administrators are told before they turn encryption on.
- Reads of protected values cost a decryption; data keys are cached per
  workspace for 15 minutes to keep that small.
- A lost key-encryption key makes protected values unrecoverable: key
  provider backups are part of operations (docs/operations).

Delivery slices:

1. Permissions, enforcement and masking of `personal`/`sensitive` across
   reads, lists, queries, reports, history, formulas and replicas; writes
   needing read; classification restricted to administrators; rollout
   grants.
2. Reveal: the route, its audit, limits and the web UI.
3. Encryption at rest: key provider interface (KMS and key file), data
   keys, the value format, history and drafts, blind indexes, the
   conversion job, rotation and `data.key_unavailable`.
4. Search terms per field; exports with `data.export`; the assistant and
   device rules of §9.
