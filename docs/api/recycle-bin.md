# Recycle bin API

**Status:** experimental

What happens to a deleted record of the [Objects API](objects.md): how long
it is kept, what restoring it brings back, what the purge removes, and the
workspace's one recycle bin across objects (ADR 0056). A record is deleted
and restored through [its own routes](objects.md#records).

## Recycle bin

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
  [Device sync](objects.md#device-sync)).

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

## The workspace's one recycle bin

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
[API clients](objects.md#api-clients) are refused them, as any route outside the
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
- `linked` is how many records that the member may read were deleted with it.
  They have no row of their own while the member sees this one. Restoring it
  brings them back, except one that waits for another deleted master.
- `belongs_to` is `null` unless a master of the record is in the bin too, so
  that the record cannot come back alone. The master is named only when the
  member may read both it and the master-detail field, and may restore both
  records: restore the master first, then the record. Otherwise it is
  `{"can_restore": false}`, which says only that something it belongs to is
  deleted. That is also the answer while two masters of the record are in
  the bin, since restoring one of them does not bring it back, and for a
  record that was deleted with one the member cannot see.

`GET /recycle-bin/types` answers `{"data": [{"object": "custom:visit",
"label": "Visit", "plural_label": "Visits"}]}`, by plural label.

### Deleting for good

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
| `recycle_bin.linked_changed` | More would go with it than was shown, a detail of it is out of the bin, or one chosen in the same request stays: ask again |
| `recycle_bin.feature_off` | It is tied to records of a turned-off plugin: turn that on first |
| `platform.unavailable` | The server failed after others had gone; the rest was not tried |

What goes is what the [purge](#recycle-bin) removes, photos and signatures
included: their files and thumbnails are erased once the transaction is
through, and never by one that is refused or undone. A link to it from a
record that stays is cleared, unless it was set to another one meanwhile. A record that went with
another of the same request answers `"deleted": true` with `"linked": 0`,
and counts once in `deleted`. Sending a request again is safe: what went
answers `resource.unavailable`, and no second audit entry is written. A body
of another shape answers `400 validation.failed`, and nothing is done.

### Emptying it

`GET /recycle-bin/empty` answers with the moment and the counts to ask the
member about:

```json
{"cutoff": "2026-12-24T10:15:00.123456Z", "count": 214, "linked": 31, "unrestorable": 6, "staying": 2,
 "fingerprint": "q3Jm8mCq0dJ1n0c1l1Hq5o7m1l7Jp2w4b9b0Yk3uX5E"}
```

`count` is every record that would go. Of those, `linked` were deleted with
another that is in the bin as well, so they have no row of their own, and
`unrestorable` are of deleted objects, which the list does not show and
nothing can restore. `staying` are those tied to a turned-off plugin, and
are not in `count`. `fingerprint` stands for the very records in `count`,
each at its version, and tells nothing else about them.

`POST /recycle-bin/empty` with `{"cutoff": "...", "count": 214,
"fingerprint": "..."}` removes the first batch, in one transaction:

```json
{"deleted": 103, "feature_off": 2, "remaining": 111, "next_cursor": "eyJ0Ijo..."}
```

Send the same `cutoff`, `remaining` as the `count` and `next_cursor` as the
`cursor` for the next, until `next_cursor` is `null`. The `fingerprint` is
for the first alone: the cursor carries the next one, and what is sent with
it is not read. A batch is 100 records,
and more when the last of them takes its details with it. `feature_off` is
how many this batch passed over; a batch can remove none and still have a
next. Records deleted after the cut-off stay, and so does what is left when
the caller stops. The last answer can have `next_cursor` `null` and
`remaining` above 0: a record with a detail that is in use, or was deleted
after the cut-off, was counted and stays.

Before a batch removes anything it counts again. Where it does not find
exactly the records the question counted, or the last batch left, it answers
`409 recycle_bin.changed` and removes nothing: ask the member again. That is
so after any change among them, a restore included, even when the number is
the same. A cut-off ahead of the server's clock answers the same. A first
batch without a `fingerprint`, a cursor that is not one and a cut-off before
1970 answer `400 validation.failed`. A batch whose answer was lost can be sent
again: it is refused as changed unless it had removed nothing.
