# Photos and signatures API

**Status:** experimental

The field types `photos` and `signature` of the [Objects API](objects.md)
(ADR 0055) hold sealed files. **No released app can have such a field yet:** its
Object Manager does not list the types, and creating one answers `400 validation.failed` with
`objects.field_type_unavailable`. A development build of the app can, in a
local workspace on a device. What follows is how they behave once they
are offered, first in a [local workspace](device.md).

## Values

A record holds references, and only the engine writes them. A photo is
`{"id", "sha256", "bytes", "width", "height", "type", "source",
"added_at"}` with an optional `caption`, in a list of up to 20, or the
field's `max_length` of 1 to 50. A signature is one object, with `signer`,
`signed_at`, `signed_version` (the record's version when it was signed) and
`version` (the one it was saved as) in place of `source` and `added_at`.

An ordinary save sends back the photos to keep, each with its `id`, in the
order wanted. It can change a photo's `caption` (up to 255 characters, none
of them a control character; `null` clears it) and drop photos, and a
signature can only be kept, sent back exactly as it was read, or cleared
with `null`. A photo may also be sent as it was read: anything it says besides
that is refused with `records.file_invalid`, not ignored.

| Code | When |
| --- | --- |
| `records.file_unknown` | It names a file the field does not hold |
| `records.file_invalid` | It is not a list of photos, or a signature, or says something else than what the field holds |
| `records.file_text_invalid` | A caption or the signer's name is too long or holds a control character, or no signer is named |
| `records.too_many_files` | The field holds as many photos as it may |

Neither type can be required, unique, indexed, searchable or given a
default, filtered or sorted by, imported or set by an automation or a quick
action. Formulas and validation rules may only ask `ISBLANK`, of the value or
of its `PRIORVALUE`, and `ISCHANGED`. A signature field tracks history
always: turning that off answers `objects.signature_history_required`, and
while the object keeps no history, that of its signatures is still kept.

## Routes

The routes, under `/objects/{api_name}/records/{id}/files/{field}`:

| Route | Purpose |
| --- | --- |
| `POST` | Add a signature: `{"image", "signer", "replaces", "shown_version"}` |
| `GET .../{file}` | The image, or a photo's small one with `?size=preview` |
| `GET .../changes` | What changed after the signature |
| `GET .../removed` | Files the field held that wait to be erased: `{"file", "removed_at", "erased_from"}`, the last first |
| `GET .../removed/{file}` | One of them |
| `POST .../removed/{file}/restore` | Put a photo back, last in the list; it counts towards the limit |
| `DELETE .../removed/{file}` | Erase a removed photo now |

- **Access.** Reading a file is reading the field on that record, and adding
  one is changing it. The `removed` routes also need the right to change
  the field. A field the caller may not read, a record they cannot see or
  one in the recycle bin, and a file the field does not hold all answer
  `404 resource.unavailable`.
- **The image** in a `POST` is a PNG in base64, at most 200 KB and 1200 by 600
  pixels. It is decoded and made again before it is stored; one that cannot
  be, or that shows nothing, answers `400` with `files.image_invalid`. Where no
  app does that, the route answers `409 files.unavailable`. It answers `201 {"id"}`. A photo is
  only ever added by the app, through its
  [own route](device.md#photos-on-a-device): this one answers `403
  files.added_by_app_only` for its field, whatever is sent.
- **Replacing.** `replaces` names the signature the field holds, which the
  member was asked about. Without it, or with another,
  `409 records.signature_changed` and nothing is stored. A signature that
  was replaced or removed can be seen, but neither put back nor erased early:
  `409 files.signature_not_restored`.
- **What was signed.** `shown_version` is the version of the record that was
  on the screen when the person signed, and becomes the signature's
  `signed_version`. One the record never had, newer than it or below 1,
  answers `400` with `records.shown_version_invalid`. Left out, it is the
  version the record has when the request arrives.
- **Kept, not saved.** If the phone locks or storage fails half way, the
  answer has the problem's own code, such as `409 storage.workspace_locked`,
  and `kept`, the file's id. The app holds the image and saves it itself
  after the unlock, so it must not be sent again. The same holds while the
  image is still being made again, and if that takes too long (`503
  files.storage_failed`); one that then turns out not to be an image
  is dropped, and the app
  [says so](device.md#photos-on-a-device). With 20 of the workspace waiting, or 40 of all workspaces, a
  new one answers `409 files.too_many_waiting`.
- **Showing.** The answer has `Content-Type` `image/jpeg` or `image/png`,
  `nosniff` and `Cache-Control: no-store`. A file that does not open answers
  `404 files.missing` or `404 files.damaged`; its record is not affected.
- **Changes** answers `{"signature", "tracked", "fields", "unrecorded"}`: the
  signature's id or `null`, whether the object tracks history now, the API
  names of the fields whose history says they changed since it was signed,
  and whether other fields changed too without history recording it, because
  the object or the field kept none at the time. An empty `fields` with
  `unrecorded` true does not mean that nothing changed. A field the caller may
  not read is in neither. It compares the versions of the record, never times.
- **Deleting the field** erases its files after 15 days. `GET
  /objects/{api_name}/fields/{field}/delete/preview` answers how many that
  would be, in `files`, beside the `quick_actions` it would delete: those its records hold, in the recycle bin too,
  without those that wait to be erased already or that a plugin that is off
  keeps. Whoever may not delete the field, or not read it, gets `403
  auth.permission_denied`. The number only informs: the deletion takes no count
  and makes its own checks. A server, which keeps no files, answers 0, and a
  signed-in device, which cannot delete a field, `403 sync.server_only`.
- **An assistant** adds, puts back and erases no file: `403`.
- **History** keeps, for photos, what was `added` and `removed` (ids and
  hashes), the `captions` changed and the new `order`, and for a signature
  its old and new reference. Audit names the ids of the files added and
  removed; events and the change log name only the field.

A server keeps no files yet, so it refuses the types too, as does a signed-in
device.
