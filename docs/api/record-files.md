# Photos and signatures API

**Status:** experimental

The field types `photos` and `signature` of the [Objects API](objects.md)
(ADR 0055) hold sealed files. **No workspace can have such a field yet:** the
Object Manager does not list the types, and creating one answers `400 validation.failed` with
`objects.field_type_unavailable`. What follows is how they behave once they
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
signature can only be kept or cleared with `null`. Whatever else a reference
says is ignored.

| Code | When |
| --- | --- |
| `records.file_unknown` | It names a file the field does not hold |
| `records.file_invalid` | It is not a list of photos, or a signature |
| `records.file_text_invalid` | A caption or the signer's name is too long or holds a control character, or no signer is named |
| `records.too_many_files` | The field holds as many photos as it may |

Neither type can be required, unique, indexed, searchable or given a
default, filtered or sorted by, imported or set by an automation or a quick
action. Formulas and validation rules may only ask `ISBLANK`, of the value or
of its `PRIORVALUE`, and `ISCHANGED`. A signature field tracks history
whenever its object does: turning that off answers
`objects.signature_history_required`.

## Routes

The routes, under `/objects/{api_name}/records/{id}/files/{field}`:

| Route | Purpose |
| --- | --- |
| `POST` | Add a signature: `{"image", "signer", "replaces"}` |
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
  be answers `400` with `files.image_invalid`. No app does that yet, so the
  route answers `409 files.unavailable`. It answers `201 {"id"}`. A photo is
  only ever added by the app: its field answers `403
  files.added_by_app_only`, whatever is sent.
- **Replacing.** `replaces` names the signature the field holds, which the
  member was asked about. Without it, or with another,
  `409 records.signature_changed` and nothing is stored. A signature that
  was replaced or removed can be seen, but neither put back nor erased early:
  `409 files.signature_not_restored`.
- **Kept, not saved.** If the phone locks or storage fails half way, the
  answer has the problem's own code, such as `409 storage.workspace_locked`,
  and `kept`, the file's id. The app holds the image and saves it itself
  after the unlock, so it must not be sent again. With too many waiting, a
  new one answers `409 files.too_many_waiting`.
- **Showing.** The answer has `Content-Type` `image/jpeg` or `image/png`,
  `nosniff` and `Cache-Control: no-store`. A file that does not open answers
  `404 files.missing` or `404 files.damaged`; its record is not affected.
- **Changes** answers `{"signature", "tracked", "fields"}`: the signature's id
  or `null`, whether the object tracks history at all, and the API names of
  the tracked fields changed since it was signed, the ones the caller may
  read. It compares the versions of the record, never times.
- **History** keeps, for photos, what was `added` and `removed` (ids and
  hashes), the `captions` changed and the new `order`, and for a signature
  its old and new reference. Audit names the ids of the files added and
  removed; events and the change log name only the field.

A server keeps no files yet, so it refuses the types too, as does a signed-in
device.
