# 0055: Photos and signatures on a record

## Status

Accepted (2026-12-24), not built. Issues #198, #331, #37. The product owner
approved the screens and the points under [As decided](#as-decided).

Chosen by the product owner: photos and a customer's signature on a visit,
on the iPhone first, for one person offline with no server, and behaving
the same once there is a server.

It amends ADR 0024 ("Standalone workspaces", "Export to Files
and backup to a folder", "Backup to the member's own cloud", "Tiered
storage") and ADR 0041 (§7), and gives the file port of ADR 0013 its first
adapter; each slice updates the text it changes. Builds on ADR 0015, ADR 0017, ADR 0035 (field permissions) and
ADR 0036.

## Context

What the code does today, checked on 2026-12-24:

- **The engine stores no file.** `FieldType` has twenty types, none for a
  file, and there is no file port.
- **A backup is one database copy.** `export_copy` writes the whole
  workspace again into a temporary file, which is then copied to the
  folder. That happens when a changed workspace closes and each time the
  app goes to the background after a change. The folder keeps five.
- **The folder port only writes and deletes** (`BackupFolders`), in one
  flat folder. Restore takes one file that the system's picker hands over
  as a copy, so it cannot reach files beside it.
- **A restored workspace gets a new key.** `import_copy` encrypts it with a
  key the new phone makes. The old key never leaves the old phone.
- **Nothing empties the recycle bin on a phone.** The purge exists in the
  engine, but no app code calls it.
- **The page may load images only from its own origin.** The shell's
  policy is `img-src 'self' data:`; `blob:` is refused.
- **A list value merges as a whole.** Conflicts are found field by field.
- **The readable export's zip** has no ZIP64: it stops at 4 GB and 65,535
  entries.

## Decision

### 1. Two generic field types

- **`photos`**: an ordered list of images, each with an optional caption
  of up to 255 characters.
- **`signature`**: one image, the signer's name and the time signed.

Neither can be unique, indexed, searchable, given a default, filtered or
sorted by, imported, or set by an automation. Formulas and validation rules
may only ask `ISBLANK` and `ISCHANGED`. The assistant bridge does not offer them.

The kernel, the shell and the native code name no business object. Field
Service declares the two fields on Visit and nothing else.

### 2. The record holds a reference, a table holds the key

A photo in a record's values:

```json
{"id": "<uuid>", "sha256": "<hex>", "bytes": 612044, "width": 2048,
 "height": 1536, "type": "image/jpeg", "source": "camera",
 "added_at": "2026-12-24T10:12:00Z", "caption": "Under the sink"}
```

- **Only the engine writes a reference.** A file enters a record by one
  route, `POST .../records/{record}/files/{field}`. An ordinary save may
  reorder, caption or drop the references the field already holds, and is
  refused with `records.file_unknown` if it names any other. So nobody can
  read a file by writing its id into a record of their own.
- **A `record_files` table**, with `tenant_id` first, ties each file to one
  record and one field and holds its encryption key, its sizes and its
  hash. The key is never in the record's values, so it is never in an API
  answer, history, an event, the audit log or a sync.
- **A file never changes.** A new picture is a new file.

### 3. Where the bytes go

One sealed file per image, in `<workspace id>.files/` beside the database,
named by its random id:

- **Sealed** with AES-256-GCM (`ring`, already a dependency), under a
  random key of its own and a fresh nonce. The workspace id, the file id
  and the variant are authenticated with it, so a file swapped for another
  does not open.
- **A preview** of 320 pixels on the long edge, up to 64 KB, is sealed as a
  second file under the same key, for lists of photos.
- **Complete file protection** comes from the directory, as it does for
  the database: the shell already checks that a new file there takes it.
- **In iOS's own device backup**, as the database is. Leaving the images
  out would bring a workspace back without its photos.

**The key is random, not derived from the workspace's key.** A restored
workspace has a new key, so files under a derived one would not open. A
random key travels inside the encrypted backup, and the same sealed bytes
serve the phone, the backup folder and a restore, with nothing encrypted
again. Destroying the workspace's key makes them all unreadable.

**Numbers.** Assumed: 0.6 MB for a photo at 2048 pixels plus 25 KB for its
preview, and 10,000 photos a year (40 a working day), so about 6.3 GB a
year. To be measured on real photos in slice 3.

| | Each backup, after a year | Five kept | Verdict |
| --- | --- | --- | --- |
| Bytes in the workspace's database | 6.3 GB written twice, several times a day, with 6.3 GB free for the temporary copy | 31 GB | Rejected |
| A second encrypted database for images | Small for records; still 6.3 GB for any new image | 31 GB | Rejected |
| **One sealed file per image** | The records, plus only new images: about 25 MB a working day | 6.3 GB, once | Chosen |
| Plain files under iOS protection only | As above | As above | Rejected: a copy of the app's files would be readable (ADR 0024's threat model), and backups must be sealed anyway |

The database would be the simplest of these: one transaction and no
orphans. It fails on backups alone. The table row and the reference add
about 0.5 KB a photo, some 5 MB a year.

### 4. Adding: at once, on a saved record

A photo or a signature is saved **the moment it is taken**, as its own
change, not with a form's Save. A record that does not exist yet offers
"Save first, then add photos". So:

- a customer's signature never waits in an unsaved form;
- a cancelled form or a discarded draft never holds a file, and ADR 0036
  §7 (a draft keeps no file) stands as written.

**The order of writes:**

1. The image is sealed to `<id>.partial`, flushed, renamed, and the
   directory flushed.
2. One transaction adds the `record_files` row, with the key, and the
   reference to the record, through the ordinary save: permissions,
   validation, version, history, audit and events.
3. If the save is refused, the file is deleted.

Adding a photo appends to the list as it is in that transaction, so two
quick photos never conflict.

**Orphans.** A crash between 1 and 2 leaves a file with no row, which
nothing can open, since its key was never stored. The sweep, at each
opening and once a day, deletes files with no row, except those being
written now, and rows whose record is gone. One process owns the
directory, so it cannot race another.

### 5. Removing

| What happens | The files |
| --- | --- |
| A photo is removed, or a signature replaced or cleared | Kept 15 days, then erased. A photo has "Put back" and "Delete now" meanwhile |
| The record is deleted | Kept while it is in the recycle bin; undeleting brings them back |
| The record is purged | Erased in the same transaction as its history |
| The field or its object is deleted | Kept 15 days, then erased |
| A plugin is turned off | Kept, as its records are |
| A record or field leaves a synced phone | Erased from the phone, once uploaded (§11) |
| Wipe, sign-out, workspace deleted | The directory is deleted and the workspace's key destroyed |

- **Erasing** deletes the key in a transaction, then the file. A crash in
  between leaves a file the sweep deletes. A row without its key stays
  only until the backup folder no longer needs the name (§9).
- **Put back and Delete now** are under "Removed photos", below the photos,
  shown only while there are some, each with the day it goes. Putting one
  back counts towards the field's limit. Delete now asks first.
- **Wipe** deletes three files by name today; it gains the directory.

**The recycle bin on the phone.** Slice 1 also runs the engine's purge in
local workspaces, for every record and not only those with photos;
otherwise deleted photos would fill the phone for good. The bin's list
already says "Deleted records are permanently removed after 15 days", but
on a phone that has not been true, and the question asked before a delete
gives no number of days. So nothing goes at the update:

- **The purge starts 15 days after the first opening with this version.**
  Until then it removes nothing, so a record deleted months ago gets 15
  more days.
- **The member is told once,** if any bin holds something: "Deleted records
  are now removed after 15 days. 12 in your recycle bins will be removed
  from 8 January. Restore any you want to keep." It names each object with
  a link to its bin, and stays until dismissed.
- **A restored backup starts the 15 days again,** with the same notice.
- **The delete question says it too:** "It moves to the recycle bin, where
  it can be restored for 15 days."

A synced phone runs no purge: its server does.

### 6. Making an image safe

**Photos** are decoded on the phone by the platform (ImageIO), then
encoded again:

- 2048 pixels on the long edge, never enlarged; JPEG at quality 0.8,
  lowered to 0.6 if the result is over 2 MB, else refused; orientation
  applied; sRGB.
- **All metadata is dropped**, location and camera included. The record
  keeps when the photo was added and whether it came from the camera or
  the library, not when it was taken.
- **Limits before decoding:** 100 MB and 100 megapixels, read from the
  file's header. ImageIO makes the smaller image directly, one photo at a
  time, so a large one is never held whole.
- **Why not Rust:** iPhone photos are HEIC by default, and there is no
  HEIC decoder in safe Rust that we would ship. The system's decoder is
  already on the phone and patched with it.
- **Rust then checks what it is given**, without decoding: a JPEG, of the
  stated size, within limits, with no metadata segment. This part is
  tested on Linux with hostile files.

**A signature** is drawn in the page, which sends a PNG as base64 in JSON.
Rust decodes it with the `png` crate under a memory limit (at most 1200 by
600 pixels, 200 KB), keeps the grey levels and encodes it again.

Only images made this way are stored or shown. There is no path for the
original, nor for SVG, HTML, PDF or video.

### 7. Taking and showing

**Taking.** A new native plugin, `device-photos`:

- **Camera:** the system's camera screen, photos only. It needs
  `NSCameraUsageDescription`, asked at the first tap: "Limiara uses the
  camera when you take a photo for a record. The photo stays in your
  workspace and is not added to your library."
- **Library:** the system's photo picker (iOS 14), which runs apart from
  the app and needs no library permission. Up to 10 at a time. A photo the
  picker cannot fetch while offline says so and the rest go on.
- **No record reaches it.** The shell checks that the member may change
  the field before opening the camera, takes the image back in memory,
  and saves it through the engine. The camera image is never written to
  disk unsealed. The picker's own temporary copy is deleted once read.
- **If the phone locks meanwhile,** the finished image waits in memory
  until the unlock. If iOS ends the app first, it is lost.
- **Camera refused in iOS:** the page says where to allow it and still
  offers the library. Android, the desktop and iPad show photos already
  there and do not offer the camera or the library for now.

**The screens,** as approved:

1. *On the visit:* Photos with their number and previews, "Take photo" and
   "Choose photos"; Customer's signature, "Not signed yet" and "Get
   signature"; the completion notes.
2. *One photo:* "1 of 3" above it, a swipe to the next, its Caption,
   Remove and Done. The caption is saved on Done and on leaving.
3. *The customer signs:* the visit's title, the date and the completion
   notes, then the space to sign, "Name of the person signing" filled in
   with the client's name to check or change, Clear and "Save signature".
   Save waits for a mark and a name.
4. *Tapping Done:* what the visit has and lacks (§8).
5. *Afterwards:* the photos, and the signature with the signer's name and
   "Signed 24 December 2026, 11:42" under it. The photo buttons stay after
   Done, which the mock-up does not show.

The shell draws these from the field types and the plugin's declarations;
"visit" and "customer" are the plugin's words.

**VoiceOver.** Each control is read by its visible words, with what it acts
on: "Photo 1 of 3, Before: leaking elbow joint", "Remove photo 1 of 3",
"Add photos", "Customer's signature, missing", "Signature of João Ferreira,
signed 24 December 2026, 11:42". Previous and Next actions stand in for the
swipe, and the space to sign is one element, "Signature area, empty" or
"signed", that takes touches directly.

**Showing.** `GET .../records/{record}/files/{field}/{file}`, with
`?size=preview`, on the app's own origin, as an ordinary image address:

- It needs no `blob:` address, no second scheme and no change to the
  content security policy, and it is the same route a server will answer.
  The page never sees a path or a key, and no preview crosses the native
  bridge.
- The engine reads the record as the member, checks the field, checks the
  record holds that file, then opens it. Anything else is `404`.
- The answer has a type from a fixed list, `nosniff` and
  `Cache-Control: no-store`.
- **When the phone locks,** the database closes, so no key can be read and
  the route answers `409 storage.workspace_locked`. The page drops the
  images it shows on the lock, on closing and on sign-out, and asks again
  after the unlock.
- **A file that does not open** shows "This photo is missing or damaged",
  with its caption. It never fails the record.

### 8. Access, history and the signature

- **Reading or adding a file is reading or changing the field:** object
  permission, sharing, field-level security and the offline lease, by the
  same code. A member who cannot read the field cannot tell it has files.
- **History** says what was added, removed, reordered or captioned, by
  whom and when, with ids and hashes, never bytes. Storing the whole old
  and new list at each change, as other fields do, would repeat it, so
  `photos` records the difference.
- **Audit** follows the record's change, naming file ids only.

**What makes a signature honest:**

- It is stored exactly as drawn and checked, with the signer's typed name
  and the phone's time, set by the engine and not by the page. Its hash
  goes into history. A signature field always records history while its
  object does.
- It cannot be edited. Until the visit is Done it can be replaced or
  removed; each is its own act, asks first, and stays in history with who
  and when. From Done on it is fixed: a Field Service rule refuses any
  change to it, adding one to a visit finished without included.
- **Later edits show.** The page under the signature lists the tracked
  fields that changed after the time signed: "Changed after signing:
  Completion notes". Completion notes does not track history today, so
  Field Service turns that on.
- The signing screen shows the title, the date and the completion notes
  above the line, so the customer sees what they sign. Notes just typed in
  the Done sheet are saved before that screen opens, so it shows what the
  record says.

**What it is not.** It is a picture of a mark, with a name and a time that
the phone gives. It does not prove who signed, and the app makes no legal
claim. Strokes, pressure, speed and timing are not sent by the page or
kept: no biometric data. Someone holding the unlocked phone can change its
clock.

**Done asks, and does not insist.** The Done action lists the checklist
("4 of 4"), the photos ("3", with Add) and the signature (with "Get
signature"), ticked or not, above the completion notes, then "Not yet" and
"Done". Missing photos or a missing signature never stop Done. The existing
rule that required checklist items must be ticked still does. Which fields
the sheet lists is a new part of a quick action's declaration, so the shell
knows none of them. After Add or "Get signature" the member is back at the
sheet.

### 9. Backup, restore and export

**The backup folder** gains one subfolder for each backup set,
`files-<set>/`, holding the sealed files as they are. The database copy in
each backup carries the keys and the list of files, so no second list can
disagree with it. The folder's provider sees sizes and counts, as today.

- **Writing.** New sealed files are copied first, each as `.partial` and
  then renamed, for as long as the trigger's time allows. Then the database
  copy is written, always. A first backup of many photos can take several
  turns, and must not hold back the records.
- **Saying so.** Until every file is there, the bar says "Records backed
  up. 340 of 1,200 photos still to copy", never plain "backed up".
- **Checking.** Each backup compares the folder's names and sizes with the
  list and copies again what is missing or cut short. "Check this backup"
  reads every file and its seal; it may download from the provider.
- **Deleting from the folder.** A file goes only when all the backups kept
  were made after it was erased, and only if this workspace wrote it.
- **A restored workspace starts a new set.** Today it continues the old
  one, so two phones can share it. One could then delete a photo the
  other's backups need. The app offers to delete the old set once the
  first backup of the new one is complete.

**A backup made by hand** goes to a folder the member picks, in the same
layout, once the workspace holds a file (As decided, 7). Without files
it stays one file through the export sheet.

**Restore** picks the folder and lists its backups, newest first. The
records come back first and the workspace opens; the photos follow, each
checked by its seal. What is absent is counted, "3 photos were not in the
backup", and each says so on its record. Picking only the backup file
still restores the records and offers to choose the folder. Free space is
checked first.

**The readable export** adds `photos/<object>/<record id>/<n>.jpg` to the
zip, and the CSV cell holds those names. The archive gains ZIP64, and the
app offers the export without photos. The files are not encrypted, as the
app already says of this export.

### 10. Limits

| Limit | Value | When reached |
| --- | --- | --- |
| Photos in one field | 20 unless the field declares another, at most 50 | "Remove a photo to add another." |
| One stored photo | 2 MB | Refused |
| One signature | 200 KB | Refused |
| Photos in a workspace | Never blocked | A notice at 5 GB and each 5 GB after, with the size also in Diagnostics |
| Free space under 2 GB | | A notice when adding |
| Free space under 500 MB | | Photos refused, `files.device_full`; a signature is still taken down to 50 MB |

Reading free space needs the disk space category in the app's privacy
manifest, with Apple's reason E174.1 (checking for room to write files, in
a way the member can see).

### 11. With a server, later

What the member sees is the same: the same fields, routes and page. None
of this is built by the slices below except the shape that allows it.

- **The server keeps files** behind the same port, on local disk or an
  S3-compatible store (#198, #37). Plugins never see its credentials. It
  treats a phone's file as untrusted: size, hash, and a decode in a bounded
  process before anyone else is shown it.
- **Upload before push.** A phone sends a file, tied to its record and
  field, then pushes the record. The server refuses a reference it does
  not hold. A record made offline goes first without its photos, as a
  lookup to an unsent record does now.
- **Resume.** Uploads go in parts, named by the file's id, so a retry
  sends only what is missing, on the member's rules for mobile data.
- **Download on demand.** Records arrive with references only. Previews
  come with them for pinned records; full photos when opened. Offline, one
  not on the phone says "Not downloaded" (#331), which is not "missing".
- **Merging.** `photos` must merge by file id, not as one value: photos
  added on two devices are both kept, and only two different captions of
  one photo conflict. That is new work in the merge.
- **Revocation.** A record that leaves the phone takes its files. Photos
  not yet uploaded are lost with it, and the member is told how many.

**Until then,** a workspace on a server does not install the two fields:
its engine says it has no file store and the installer leaves them for the
upgrade that brings one. A signed-in phone therefore does not show them.

## Slices

Each merges by itself.

1. **The file port and storage.** Sealed files, `record_files`, the
   sweep, wipe, and the recycle bin's purge on the phone with its notice
   (§5). No field can use the port.
2. **The two field types.** Values, saves, history, access and the routes,
   on SQLite, with the PostgreSQL types refused. No released app can
   create such a field: the Object Manager does not list the types, and
   the engine refuses them outside tests.
3. **Capture.** `device-photos`, checking and re-encoding, the photo list
   and the signature screen, reached only in development builds. Real
   sizes are measured.
4. **Backup, restore and export** (§9).
5. **Turned on, with Field Service.** The types are allowed, and Visit
   gains `photos` and `customer_signature`, both personal data with
   history on, the rule of §8 and the Done sheet. The installer learns to leave
   out fields a workspace has no file store for (§11).
6. **Tidying up.** Limits, notices, Diagnostics, "Check this backup".
7. **With a server** (§11), in slices of its own.

**Backup comes before Field Service, not after it.** No backup made by a
released app can miss photos without saying so, because no released app
can hold a photo until slice 4 is in. As a second guard, `export_copy`
refuses a workspace that holds files unless its caller says how they are
backed up. An app older than slice 4 already refuses a newer backup: it
does not know the migration.

**Testing.** On Linux: sealing, a crash at each step of §4 and §5, the
sweep, access, hostile images, the backup folder in memory with missing
and damaged files. In CI's simulator: the picker, re-encoding, metadata
gone. Only on an iPhone: the camera, a lock while it is open, memory with
48-megapixel photos, a large backup to iCloud Drive.

## Alternatives considered

- **Bytes in the database, a second database, plain files:** §3.
- **Also saving photos to the phone's library.** It puts pictures of
  customers' homes in the member's own cloud, and needs a permission.
- **Saving photos with the form.** It needs a staging area, drafts that
  hold files and more ways to leave orphans, and can lose a signature.
- **Naming files by content hash,** as ADR 0013 and ADR 0024's backup
  section say. Names in the member's cloud would show when two files are
  equal. ADR 0024's "Tiered storage" already asks for random names; this
  settles it. The hash stays inside the encrypted database.
- **Keys derived from the backup key,** as "Tiered storage" proposes. A
  new recovery key would mean sealing every file again.
- **A related "attachment" object.** Better for many files of any kind on
  any record (#198), and it can use this port. It is more than a visit
  needs.
- **`blob:` addresses or a second scheme:** §7.

## Consequences

- The kernel gains its first files, and every way a record can leave must
  now take them along. The sweep is the net under that.
- A backup becomes a folder with parts, and can be incomplete for a while.
- An erased photo can still be opened from an older backup in the folder
  until that backup is rotated out, by whoever holds the recovery key.
- Fine detail beyond 2048 pixels is lost for good.

## As decided

By the product owner, 2026-12-24, with the screens of §7:

1. **Done never requires photos or a signature.** The Done sheet shows what
   is missing, with Add and "Get signature". Required checklist items still
   block Done.
2. **A signature can be replaced or removed until Done,** recorded in
   history, and is fixed after it. Photos may still be added after Done.
3. **A reduced copy only,** 2048 pixels on the long edge, never the
   original.
4. **Never written to the phone's photo library.**
5. **Visits first.** Other objects later, through the same field types.
6. **A removed photo is kept 15 days,** with "Put back" and "Delete now".
7. **A backup made by hand becomes a folder.**
8. **Workspaces on the phone only come first.** Workspaces on a server get
   the fields with the server slices.

## Checked and assumed

**In Apple's documentation (2026-12-24):**
[complete protection](https://developer.apple.com/documentation/foundation/fileprotectiontype/complete)
makes a file unreadable while the phone is locked; the
[photo picker](https://developer.apple.com/documentation/photokit/delivering-an-enhanced-privacy-experience-in-your-photos-app)
runs in a separate process and needs no permission, and exists from iOS
14; the
[camera usage text](https://developer.apple.com/documentation/bundleresources/information-property-list/nscamerausagedescription)
is required; the camera source of `UIImagePickerController` is not
deprecated, while its library source is; a
[picked folder](https://developer.apple.com/documentation/uikit/providing-access-to-directories)
gives access to its subfolders and new files; ImageIO can apply
orientation while making a smaller image; background time is finite and no
length is promised; reason E174.1 is as §10 says.

**Assumed, to be shown in the slices:**

- The photo sizes of §3, and that quality 0.8 is good enough.
- That ImageIO keeps memory low for HEIC of 48 megapixels.
- That the web view keeps no image after the page drops it, and honours
  `no-store` on the app's own scheme.
- That iOS's own device backup returns the database, the files and the
  keychain entry together.
- That a folder of 10,000 files lists fast enough in each provider.
