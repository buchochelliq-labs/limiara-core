# 0055: Photos and signatures on a record

## Status

Accepted (2026-12-24). Issues #198, #331, #37. The product owner
approved the screens and the points under [As decided](#as-decided), five of
them on 2026-12-25.
Slice 1 is built: the file port and storage, and the recycle bin's purge on
the phone with its notice, with the changes under
[As built, slice 1](#as-built-slice-1). Slice 2 is built too: the two field
types with their routes, as [As built, slice 2](#as-built-slice-2) says. So
is slice 3, capture, in development builds only, as
[As built, slice 3](#as-built-slice-3) says. No released app can create, show
or use such a field yet.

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
may only ask `ISBLANK`, of the value or of the one before, and `ISCHANGED`. The assistant bridge does not offer them.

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
  the database. The shell checks today that a new file in the parent
  directory takes it; it must make the same check inside each
  `<workspace id>.files/` before the first image goes there.
- **A gate of their own,** which does not exist yet: today a wipe and the
  closing of files on a lock take only the mutex over the open databases.
  Each workspace gets a read-write lock for its files:
  - Sealing and saving one image, reading one, or erasing one takes it
    shared, once. A wipe and the closing on a lock take it alone.
  - The order is always the open workspace (`local_open`), then this gate,
    then the databases' mutex.
  - It is never held while a file is copied to or from a folder, a sheet is
    open or the camera is showing, since the phone's lock would wait. A
    copy the lock or a wipe cuts short fails and is tried again.
- **In iOS's own device backup**, as the database is. Leaving the images
  out would bring a workspace back without its photos.

**The key is random, not derived from the workspace's key.** A restored
workspace has a new key, so files under a derived one would not open. A
random key travels inside the encrypted backup, and the same sealed bytes
serve the phone, the backup folder and a restore, with nothing encrypted
again. Destroying the workspace's key makes the phone's copies unreadable;
copies in a backup folder still open with that backup's key.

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
3. If a rule or a permission refuses the save, the file is deleted and the
   member is told why. **If the phone locked, or storage failed, between 1
   and 2,** the save answers `storage.workspace_locked` or an error: the
   image, its key and its file are kept, and the save is tried again after
   the unlock. It may be the only copy. An error can also come after the
   save was made, so the retry looks for the file's id first: if it has a
   row, the save is answered as done and adds nothing.

Adding a photo appends to the list as it is in that transaction, so two
quick photos never conflict.

**Orphans.** A crash between 1 and 2 leaves a file with no row, which
nothing can open, since its key was never stored. The sweep runs at each
opening, at each unlock and once a day, in this order, so that a photo saved meanwhile is
never taken for an orphan:

1. it lists the files in the directory;
2. it notes the ids being written or waiting to be saved again (an id is
   noted there before its file exists, and leaves only after the commit);
3. it reads the rows, and deletes the listed files that are in neither. A
   row counts only while it **holds a key**.

A keyed row whose record is gone is erased as in §5. One process owns the
directory. At launch, a `.files` directory whose workspace is not in the
device's list and has no database is deleted, as a cut-short wipe leaves
one; if the list cannot be read, nothing is.

### 5. Removing

| What happens | The files |
| --- | --- |
| A photo is removed, or a signature replaced or removed | Kept 15 days, then erased. A photo has "Put back" and "Delete now" meanwhile |
| The record is deleted | Kept while it is in the recycle bin; undeleting brings them back |
| The record is purged | Erased in the same transaction as its history |
| The field or its object is deleted | Kept 15 days, then erased |
| A plugin is turned off | Kept, as its records are, removed ones too, until it is on again |
| A record or field leaves a synced phone | Erased from the phone, once uploaded (§11) |
| Wipe, sign-out, workspace deleted | The directory is deleted and the workspace's key destroyed |

- **Erasing** removes the key in a transaction, then deletes the file. A
  crash in between leaves a file the sweep deletes.
- **A row without its key stays** as a marker, also when its record is
  purged, until its copy is gone from the backup folder (§9). A workspace
  that never made a backup keeps no markers.
- **The date below can make the 15 days longer,** and "Removed photos"
  shows the day that results.
- **Put back and Delete now** are under "Removed photos", below the photos,
  shown only while there are some, each with the day it goes. Putting one
  back counts towards the field's limit. Delete now asks first.
- **A removed file has a read of its own,** since the ordinary route
  answers only for files the record holds: `GET .../files/{field}/removed`
  lists them, and `.../removed/{file}` answers one. Both make the same
  checks on the record and the field, and also need the right to change
  the field, since they exist to undo a change. A replaced signature can
  be seen there, not put back.
- **Wipe** deletes three files by name today; it gains the directory.

**The recycle bin on the phone.** Slice 1 also runs the engine's purge in
local workspaces, for every record and not only those with photos;
otherwise deleted photos would fill the phone for good. The bin's list
already says "Deleted records are permanently removed after 15 days", but
on a phone that has not been true, and the question asked before a delete
gives no number of days. So nothing goes at the update:

- **One date decides.** The workspace keeps the day before which nothing is
  purged, neither records nor removed files. While there is none, nothing
  is purged at all.
- **It is set when the member has been told,** not when the workspace
  opens, since the app can open one with no one looking. Once, if any bin
  holds something, the page says: "Deleted records are now removed after a
  time. 12 in your recycle bins will be removed from 15 January. Restore
  any you want to keep." It names each object with a link to its bin and
  stays until dismissed. A deleted object cannot be brought back, nor can
  its records, so they go with the rest: the notice counts them, and says
  they can no longer be restored where the link would be. The page reports
  that it was shown once the text and every bin named have been in front
  for a second and a half, together or one after another, and that sets the
  date. It is accepted that this shows the notice was on the screen, not
  that it was read: with VoiceOver, a member may have it on the screen and
  not hear it yet. It is announced, stays until dismissed, and leaves 22
  days. With empty bins, the first time the page is in front
  sets it.
- **It is always 22 days ahead:** the 15 days and 7 more, the largest jump
  of the clock that goes unnoticed.
- **A jump of the clock sets it again,** 22 days from the clock's new time.
  A jump is a clock more than an hour earlier than the latest time the
  workspace has seen, or more than 7 days later. A step back of an hour or
  less is a phone correcting its clock, which happens often, and would
  otherwise put the date off for ever: it changes nothing, and the latest
  time seen stays where it was, so such steps do not add up unnoticed. The
  date is set from that latest time, so the 7 spare days still cover the
  whole notice; a record deleted during such a step can lose that hour of
  its 15 days, and no more. That time is checked at each opening, each
  hour while open, before a purge, and in the transaction of each delete
  and removal, since a delete takes its time from the clock. So a record
  deleted while the clock was behind is not purged when it is corrected. Two
  limits are accepted: a phone opened less than once a week may keep
  deleted records for as long as that goes on, and a clock moved ahead by
  7 days or less at a time is not noticed. Such moves add up: each takes as
  much as it moved off the 15 days of every record then in a bin and off
  the wait for the date, so several in a row, each seen by the app before
  the next, can use up all of both.
- **A restored backup has no date** and tells the member again. The storage
  layer empties a list of tables as it finishes a restored file, as it
  empties one in copies today, before the workspace is first opened.
- **A plugin that is turned off** hides its objects and their bins. Today
  the engine's purge would take their records all the same. It must pass
  over them, over their masters and their details in other objects, and
  over every deleted record tied to one of those in turn, as a junction
  record ties its two masters, since they come back only together; and over
  removed files in fields the plugin adds elsewhere. The notice must not
  count them. Turning the plugin on clears the date, so the member is told,
  with bins they can open, before any time starts.
- **The delete question says it too:** "It moves to the recycle bin, where
  it can be restored for 15 days." *(Amended 2026-12-25: on a server only. In
  a workspace kept only on a phone a record goes after 15 days or on the
  removal date, whichever is later, so the question promises no number of
  days: "where it can be restored until the day shown there". For the files
  of a deleted field it says "at least 15 days".)*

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
- **Rust then rewrites what it is given**, without decoding: it keeps only
  the JPEG segments on a short list (tables, frame, scan, restart interval
  and the plain `JFIF` header), drops every other, and refuses bytes after
  the end marker, a size other than the one stated, or anything over the
  limits. This part is tested on Linux with hostile files.
- **The page cannot send a photo's bytes.** On a phone the `POST` route
  takes image bytes for a `signature` only; for `photos` the page asks the
  shell to open the camera or the library, and the shell hands the image to
  the engine itself. A browser's upload comes with the server, which
  decodes it (§11).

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
  until the unlock and is then saved (§4). If iOS ends the app first, it
  is lost.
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
   "Signed 24 December 2026, 11:42" under it. On a Done visit "Take photo",
   "Choose photos" and a photo's Remove stay, and "Get signature" stays
   while there is no signature. The mock-up does not show these.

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
  and when.
- **After Done,** a Field Service rule refuses to change or remove a
  signature that is there. While there is none, a first one may still be
  added; it shows its real date and time, so it is plain that it came
  later. Once added, it is fixed too.
- **Later edits show.** The page under the signature lists the tracked
  fields changed since: "Changed after signing: Completion notes". It
  compares record versions, never times: the signature keeps the version it
  was saved as, and history, which holds only a time today, gains the
  version of each entry. The title and the scheduled date already track
  history; completion notes do not, so Field Service turns that on.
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

**Photos after Done** may be added and removed. A removal is recorded in
history and can be put back for 15 days, as before Done.

### 9. Backup, restore and export

**The backup folder** gains one subfolder for each backup set,
`files-<set>/`, holding the sealed files as they are. The database copy in
each backup carries the keys and the list of files, so no second list can
disagree with it. The folder's provider sees sizes and counts, as today.

- **The records first.** The database copy is written first, always, then
  the sealed files it lists that the folder lacks, each as `.partial` and
  then renamed. A large first copy of photos never holds back the records.
- **Going on until done.** Files still to copy are a reason of their own to
  run. Today a backup is due only after a change, and a success clears
  the mark, so an unchanged workspace would stop half way. The copying
  runs in batches while the app is in front, without a new database copy,
  and starts again at the next opening. Going to the background gives it a
  little more time; once the phone locks, the sealed files cannot be read
  and it waits.
- **Saying so.** Until then the bar says "Records backed up. 340 of 1,200
  photos still to copy", never plain "backed up". The numbers count the
  files listed in the last database copy that are not in the folder.
- **Checking.** Each run compares the folder's names and sizes with that
  list and copies again what is missing or cut short. A file the provider
  has moved off the phone (iCloud's `.<name>.icloud`) counts as present,
  with its size unknown. "Check this backup" reads every file and its
  seal; it may download from the provider.
- **A sequence number, not a time.** Each backup gets the next number, one
  above the highest of the folder's and the workspace's own. It is saved in
  the workspace **before** the database copy is made, and written in the
  manifest and the file's name. The folder is listed without holding the
  workspace; if it does not answer, the workspace's own number serves.
  Keeping five goes by it too.
- **Deleting from the folder.** Erasing a file notes the last number given
  out. Its sealed copy goes only when every backup of the set in the folder
  has a higher one, **those made by hand included**: they carry the same
  set id and are never rotated, so one keeps its photos until the member
  deletes it.
  - The number is read from the name, so a backup the provider has moved
    off the phone still has one: the listing already turns its placeholder
    into the plain name. It is never opened or downloaded for this.
  - Backups named as before slice 4 hold no photos and do not count.
  - If the folder cannot be listed, or a backup's name cannot be read
    because it was renamed, nothing is deleted.
- **A restored workspace starts a new set.** Today it continues the old
  one, so two phones can share it, and one could delete a photo the
  other's backups need.
- **A new recovery key starts a new set too,** as it does today. Every file
  is then copied again. The files' own keys do not change, so someone with
  the old recovery key and an old backup can still open the photos that
  backup lists, in either set. Closing that would mean sealing every file
  again, and they hold those photos in the old backup already; the app says
  that a new key does not protect earlier backups.
- **The old set** stays. The app offers to delete it only when every file
  the workspace still needs is on this phone and in the new set, and says
  first that another phone may be using it. If a photo was missing, it is
  never offered.

**A backup made by hand** goes to a folder the member picks, in the same
layout, once the workspace holds a file (As decided, 7). Without files
it stays one file through the export sheet.

**Restore** picks the folder and lists its backups, newest first. The
records come back first and the workspace opens; the photos follow, each
checked by its seal. The folder's bookmark is kept with the workspace's
entry until the last file is in, so a restore cut short goes on at the next
opening. A file not yet downloaded by the provider is fetched, not counted
as missing. What is absent is counted, "3 photos were not in the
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
update that brings one. A signed-in phone therefore does not show them.

## Slices

Each merges by itself.

1. **The file port and storage.** Sealed files, `record_files`, the
   sweep, wipe, and the recycle bin's purge on the phone with its notice
   (§5). No field can use the port.
   *Tests:*
   - sealing, and a file swapped for another; a crash at each step of §4
     and §5; protection inside `.files/` (simulator: set; iPhone:
     enforced);
   - a wipe and a lock during a write and a read; a lock that does not wait
     for a folder copy;
   - the sweep with a photo saved between each of its steps, and with a
     file whose row has lost its key; a retry after a commit that
     succeeded; markers kept when the record is purged; directories left at
     launch, with the list readable and not;
   - the purge: no date until the notice is shown, a launch in the
     background included; a delete with the clock 30 days behind, then
     corrected; the date set while the clock is behind, by 5 and by 30
     days; the clock ahead and left so; the date gone after a restore; a
     plugin off, then on.
2. **The two field types.** Values, saves, history, access and the routes,
   on SQLite, with the PostgreSQL types refused. No released app can
   create such a field: the Object Manager does not list the types, and
   the engine refuses them outside tests. History entries gain the
   record's version.
   *Tests:* a reference to another record's file; the ordinary and the
   removed read without the record, the field or the right to change it;
   photo bytes from the page refused; a lock between seal and save keeps
   the image and saves it after; "Changed after signing" with the clock
   turned back.
3. **Capture.** `device-photos`, checking and re-encoding, the photo list
   and the signature screen, reached only in development builds. Real
   sizes are measured.
   *Tests:* JPEGs with metadata, unknown segments, a false size and bytes
   after the end; hostile PNGs; in the simulator, the picker, re-encoding
   and metadata gone; each control's VoiceOver label.
4. **Backup, restore and export** (§9).
   *Tests,* on a folder in memory: the records written when every photo
   copy fails; copying that goes on with nothing changed and after a
   restart; a lock half way; a placeholder; a backup by hand keeping an
   erased photo's file; an evicted backup, and a renamed one; order with
   the clock turned back; a photo erased before, during and after the
   database copy; numbers when the folder is ahead or does not answer; a new recovery
   key; a restore cut short and resumed; missing and damaged files; the
   old set offered only when all is restored and copied.
5. **Turned on, with Field Service.** The types are allowed, and Visit
   gains `photos` and `customer_signature`, both personal data with
   history on, the rule of §8 and the Done sheet. The installer learns to
   leave out fields a workspace has no file store for (§11).
   *Tests:* Done with nothing, and with a required checklist item open; a
   signature changed and removed before Done, and both refused after it; a
   first signature added after Done, with its real time, then fixed; a
   photo added, removed and put back after Done; the buttons a Done visit
   shows, with a signature and without; notes typed in the sheet shown to
   the customer; a workspace on a server without the fields.
6. **Tidying up.** Limits, notices, Diagnostics, "Check this backup".
7. **With a server** (§11), in slices of its own.

**Backup comes before Field Service, not after it.** No backup made by a
released app can miss photos without saying so, because no released app
can hold a photo until slice 4 is in. As a second guard, `export_copy`
refuses a workspace that holds files unless its caller says how they are
backed up. An app older than slice 4 already refuses a newer backup: it
does not know the migration.

**Only on an iPhone:** the camera, a lock while it is open, memory with
48-megapixel photos, a large backup to iCloud Drive.

## As built, slice 1

Where the file port and storage differ from the text above, or settle what
it left open:

- **A lock refuses first, then waits, but not for long.** From its start
  nobody new gets a database or a file. A save or a read that already has
  its connection or its file may finish, for 2 seconds in all, however many
  gates and connections are held; the lock then goes on. A save that needed
  the database later is kept and tried again. A database left open past
  that, behind another's opening or wipe, closes as soon as that ends unless
  the device unlocked first.
- **A lock and an unlock take effect in the order they were asked for.** An
  unlock during a lock waits for it to end.
- **A wipe waits up to 10 seconds in all,** for files, connections and other
  workspaces being opened or wiped, then goes on, since it must
  happen. A straggler then has no key or no database, and what it leaves is
  swept, or deleted at the next launch.
- **Closing files takes the gates too,** not only a lock and a wipe, with
  the lock's limit.
- **One save at a time asks for a folder's protection,** and a folder made
  again is protected again. At launch the shell protects the folder itself
  but does not list the files in it, which can be thousands; it does before
  the first file of each launch goes there.
- **A marker forgets the content's hash** with the key, since the hash
  could show which picture it was. The row keeps its ids, sizes and dates.
- **Markers are forgotten by the sweep,** and only when the workspace
  certainly has no backup key. A key that cannot be read keeps them.
- **Only a refusal known to be final deletes the image:** a rule, a
  permission, a missing record, a unique value another record holds, or a
  record or its master in the recycle bin. Any other answer keeps it, codes
  added later too, since it may be the only copy: a version conflict, a
  time-out or an expired lease can pass when the save is tried again. A save
  tried again after a final refusal gets that refusal again.
- **A save given up half way keeps the image,** its key and its place in the
  sweep's notes, with whoever asked for it.
- **Links are never followed.** A link in the place of the directory or of
  a file is refused, and deleting one leaves what it points to.
- **On iOS, no protection means no file.** If the shell gave no way to
  protect the directory, or its check fails, nothing is written there.
- **A backup of a workspace that holds files is refused** until slice 4
  carries them, so that no backup silently lacks them.
- **PostgreSQL has no `record_files` table.** A server has no file store
  before §11, and where a server keeps files' keys needs its own decision.
  Its store refuses a file with `files.unavailable`, and erases none.
- **The purge erases a record's files itself,** in its own transaction.
  Removed files, and those of deleted fields and objects, go in the same
  transaction on the phone, at most 100 at a time, and only once the date
  has come. A purge that fails or is cut short keeps the records and the
  files, or leaves files without a key for the sweep.
- **Deleting a field or an object notes the clock,** as deleting a record
  does, and takes its time from the same clock, since its files wait from
  then.
- **The purge gives way to a lock, a close and a delete of the workspace:**
  the batch under way is undone rather than waited for, and the next pass
  does it again. The sweep stops at the lock, and is stopped before the
  files close. A batch cut short while it commits may have been committed,
  so the next automatic backup is made as after a change. Deleting another
  workspace than the open one ends no batch: it waits for it.
- **The sweep also runs at each unlock,** since a lock can cut the purge short
  between taking the keys and deleting the files.
- **A record the bin holds for a plugin that is off keeps all its files,** also
  those it stopped holding, or of a deleted field, more than 15 days before.
  The purge's rule for the record decides for its files.
- **The notice names files too.** Files that a record stopped holding, and
  those of a deleted field or object, are counted for each object, in a list
  of their own beside the records in the bins. Their record can be one of
  those. No date is set until the page reports that it
  named them. A page that does not know of them sets none while any wait.
  The erasing and the count read the same query.
- **Before a field or an object is deleted** the engine can say how many files
  that would newly leave to be erased, to those who may delete it and may read
  the field. It leaves out files that wait already, and those a plugin that
  is off keeps. The
  Object Manager asks before it deletes any field, whether or not it holds
  files, and says the number when there are some, and how many quick actions
  are deleted with it, or that this could not be checked. It only informs: the deletion makes its own checks. No
  page deletes an object.
- **Erased files are counted and logged,** by number only: no id, name or path.
- **A backup copy is asked itself whether it holds a file's key,** before it
  is committed, since the purge and the sweep can erase the last one while
  the copy is made. A file saved meanwhile refuses the copy too.

## As built, slice 2

Where the field types differ from the text above, or settle what it left
open:

- **What keeps them out of a released app** is a feature of the engine's
  crate, `file-fields`, which gives a method that only tests call. A test
  reads every manifest and refuses it outside `dev-dependencies`. Without
  it, on PostgreSQL and in a replica the engine refuses the types.
- **A field cannot be required.** A file is added to a record that is there
  already, so a required one could never be saved the first time. A rule can
  ask for one later.
- **The limit is the field's `max_length`,** 1 to 50, and 20 when it has none.
- **What an ordinary save sends is read for its ids and captions only.** The
  engine copies the rest of each reference from what the field holds, and
  refuses one that says otherwise.
- **An image belongs to the app, not to the request.** From the moment it is
  accepted, the open workspace's keeper holds it, with the sweep's note,
  until it is saved or refused. A page that goes away, a lock and a close all
  leave it there. It is tried again as the workspace opens, at each unlock
  and each hour, in the order the images came, always through the open
  workspace's own files. Deleting the workspace drops it. At most 20 of a
  workspace wait, and 40 of all. A signature's image is made again within the
  same task, one at a time, and has its place from the start: cut short, it is
  made again from what came.
  They are in memory: ending the app loses them, as §7 accepts.
- **What makes an image again may hang** and cannot be stopped then. A try
  waits 5 seconds for it, and 10 for its turn, and the answer says that the
  image is kept. The others go on without it. Each image has one such thread
  at most and all of them three; with three hanging, signatures wait until the
  app restarts and photos are still saved. What a slow one makes in the end is
  taken by the next retry. One retry runs at a time.
- **The answer says when an image is kept,** with its id, so that the page
  does not send it a second time.
- **Replacing a signature names the one it replaces.** A second tap, or an
  image that waited, is otherwise refused and deleted, and never takes the
  place of a signature the member was not asked about.
- **A signature keeps two versions:** the one it was saved as, and the one the
  record had when it was signed. "Changed after signing" starts at the
  second, so an edit made while the image waited is shown, and so is what
  an automation changed in the very save that added it. The page can say which
  version was on the screen, and one the record never had is refused; when it
  does not, it is the version at the time of the request.
- **Changes that history did not record are said to be there.** History can be
  turned off, for the object or a field, and on again. Each write therefore
  keeps with its activity entry the names of the fields it changed that no
  history entry tells of, and the answer says `unrecorded` when a later write
  has one the member may read. It does not name them, and when only a field
  the member may not read changed, it says nothing, as with that field's
  history. A field that never keeps history counts too, and so does a
  roll-up. The question also answers whether the object tracks history now.
- **A signature's own history is always kept,** also while the object keeps
  none, so that adding, replacing or removing one always leaves its entry.
- **"Changed after signing" leaves out** the signature field itself, fields
  deleted since, notes that were turned off and those the member may not read.
- **An assistant does nothing with files:** it is refused adding one, putting
  one back and deleting one now.
- **A form shows neither type,** so no save of a form sends a reference and no
  draft keeps one, until slice 3 brings the photo list and the signature screen.
- **A removed file's row keeps the reference** the record held, caption or
  signer included, so that "Removed photos" can show it. It goes with the
  key.
- **A signature is neither put back nor deleted now.** It stays to be seen
  until its day. The text above says the first; the second follows from it,
  since a member could otherwise hide a signature they replaced
  (As decided, 13).
- **"Delete now" is audited** as an act of its own, `records.record.file_erased`,
  with the file's id. It is no change of the record.
- **No signature is taken yet.** The route is there, but what decodes and
  makes the image again comes with slice 3; without it the answer is
  `files.unavailable`. What arrives is never stored as it came.
- **The readable export leaves the cell empty** until slice 4 names files in
  it.
- **The notice still counts by object,** as in slice 1, for whoever may see it:
  it says how many files go, also those of a field that member may not
  read, and names no field (As decided, 12).

## As built, slice 3

Where capture differs from the text above, or settles what it left open:

- **Three gates keep it out of a released app.** The engine's `file-fields`
  feature is on only in the device shell's `development-file-fields`, which
  does not compile without debug assertions, and a test reads every manifest
  and the TestFlight workflow. The native plugin starts in debug builds only.
  The web screens are left out of every build but the development server's
  and `pnpm build:development`, and the release check looks for them in the
  web build, in CI as well as before TestFlight.
- **The picker and the camera give the app a reduced copy only.** ImageIO
  reads the size from the header, refuses more than 100 MB or 100
  megapixels and any type but HEIC, HEIF, JPEG, PNG and WebP, and makes a
  smaller image straight from the file, turned the right way up. It is drawn
  again in sRGB on white, at quality 0.8, or 0.6 when that is over the
  limit. The preview is 320 pixels.
- **The picker hands a photo over as a file,** the original with its place, in
  the app's temporary directory: in the simulator, a folder that iOS makes for
  each under `TemporaryItems`. The plugin moves it to a folder of its own under
  complete protection, reads it and deletes it. If iOS ends the app before that,
  the file stays, and iOS does not clear it. So each launch deletes what is left
  in both places, and so do the end of each pick and deleting a workspace, which
  leaves an open picker alone until it ends. Nothing else in the
  temporary directory is touched. The `ios` workflow leaves such files before a
  launch, and checks where the picker's copy was.
- **The shell checks the copy again, in Rust,** segment by segment: baseline
  JPEG only, with the tables and the picture kept and everything else dropped,
  comments and colour profiles included. A size that is not the picture's, a
  second picture, a segment out of place or bytes after the end refuse it. It
  does not decode the picture.
- **A signature is a PNG** of at most 200 KB and 1200 by 600 pixels, read
  from its header before anything is decoded, with 8 MB for the decoder. It
  is decoded and written again. An animated or a blank one is refused. The
  `png` crate, already in the shell's lock file, does this.
- **Photos already on their way count** towards what the field may hold, and
  towards the most the app keeps waiting, 20 for a workspace and 40 for all. The
  picker offers no more than there is room for, at most 10. With no room, neither
  the camera nor the picker opens.
- **A photo that iCloud does not deliver in a minute** is said not to have
  been fetched, and the rest go on.
- **While photos are fetched, made safe and saved,** the section says "Adding
  photos…", and its two buttons do nothing until it is over.
- **A photo that is lost is told of once,** wherever the member is by then. The
  request that asked for it goes on without its page, and cannot know whether
  anybody hears its answer. So the app notes every lost photo under an id of its
  own, and the answer has the same id. A page that shows the answer says so by
  that id; with no page left, the notice on every page tells of it. While the
  app cannot hear that, as behind a lock, the page says it again at each look.
- **The notice stays until the member hides it,** also when the app was closed
  (As decided, 11). It says what it was, when, why, and has a way to the
  record. The workspace's own sealed database keeps for each, in
  `refused_files` (migration 0088): the image's id, the record's, the field's,
  when it was taken and the refusal's code. It holds the last 100. One goes when it
  is hidden or its record is purged, and all go with a wipe. The notice reads the
  record's name when it is shown, and keeps none. It is told only to
  a member who may read the record and the field, also while the record is in
  the recycle bin, which is often why the photo was refused. While a plugin
  that is turned off hides the record, the notice waits; with its object
  deleted, which nobody can undo, nobody is told.
- **A refusal while the workspace is closed or locked** waits in memory and is
  written at the unlock or the next opening. If iOS ends the app before that,
  nobody is told of that one: the photo and the word of it are both lost. The
  same holds for an image still waiting to be saved. A restored backup has the
  notices it was made with, so one that was hidden since can come back. They
  leave the phone in no other way: the readable export has none, a workspace on
  the phone does not sync, and no assistant reaches it.
- **A signature refused after its page has gone is not told of yet,** as when iOS
  ends the web view during the save: the request goes on without the page and
  takes its answer for heard. That is on the roadmap. One that waited and was
  refused later is told of.
- **A camera that a restriction turns off,** such as Screen Time, has a reason
  and words of its own, since Settings has nothing to allow then.
- **Leaving a signature that was begun asks first** (As decided, 10): the way
  back, Back, a swipe back and Escape alike, when there is a stroke or a name
  that is not saved. "Keep signing" has the focus. Under the cover of a locked
  phone nothing can be asked, so the signature stays and Back does nothing.
- **Back leaves the photo or the space to sign, and never the record,** also the
  second time, when the first one had to stay for a caption that was not saved.
- **A signature carries the version of the record that was on the screen**
  when the space to sign was opened, so that a change made while the person
  signed counts as one after it.
- **When the app refuses a signature** because it holds another record or
  signature than the page showed, the page reads the record again and the strokes
  stay. If a signature came meanwhile, the page asks whether to replace it and,
  on yes, saves over that one alone; if yet another came, it asks again. Nobody
  signs again. If the version that was shown is not one of the record's,
  the person looks at the record and signs again, since what they saw is not what
  is there.
- **The screens sit on the ordinary record page,** after Details, one section
  for each field. The way back says what the record is called ("Visit"). The
  signing screen shows the record's name and the day its object says it
  starts. The completion notes and the client's name wait for a declaration of
  what a person signs, in slice 5.
- **Beyond the approved screens:** Previous and Next buttons over a photo, for
  whoever cannot swipe; Replace and Remove under a signature, which ask first;
  the removed photos and the earlier signatures, closed until asked for;
  a photo keeps its whole height and width, with the dark around it.
- **A caption that cannot be saved keeps the member on the photo,** with a
  button to leave without it.
- **Return in the signer's name does not save.** Only the button does.
- **While the phone is locked** the page holds no image: it takes them out, and
  asks for them again after the unlock. A long press offers no saving of a
  picture elsewhere.
- **The space to sign is one element with a name,** "Signature area, empty" or
  "signed". A web page cannot ask VoiceOver to let touches through, as
  a native view can: a member who uses VoiceOver and signs double-taps and
  holds first.
- **The camera's reason is in English** in every build, and in draft Portuguese
  in those that preview languages.
- **The simulator has no camera,** so a debug build there makes a picture up,
  with a place, a camera's name and a comment in it, and takes it through all the
  rest. The `ios` workflow checks what was stored, then drives the picker and
  the signature by the names VoiceOver reads.

**Still to be shown on an iPhone:** the camera, its permission and a lock while
it is open; memory with 48-megapixel HEIC photos; and the sizes of real photos,
which the simulator's made-up one does not tell. The sizes of §3 stay an
assumption until then. **And that what a real iPhone's JPEG encoder writes passes
the strict check in Rust:** if it does not, every photo is refused, and only the
simulator's encoder has shown that it does.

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
   history. After Done, one that is there is fixed; while there is none, a
   first one may still be added, showing its real date and time.
3. **A reduced copy only,** 2048 pixels on the long edge, never the
   original.
4. **Never written to the phone's photo library.**
5. **Visits first.** Other objects later, through the same field types.
6. **A removed photo is kept 15 days,** with "Put back" and "Delete now".
7. **A backup made by hand becomes a folder.**
8. **Workspaces on the phone only come first.** Workspaces on a server get
   the fields with the server slices.
9. **After Done, photos may be added and removed.** History records a
   removal, and it can be put back for 15 days.

And on 2026-12-25:

10. **Leaving a signature that was begun asks first,** with "Keep signing" as
    the safe answer. A lock asks nothing.
11. **The notice that an image could not be saved stays until it is hidden,**
    also when the app is closed. Ids, a time and a code are kept for it, in the
    workspace's own database.
12. **The notice before the removal date counts the files of fields the member
    may not read** as well, by object and without naming the field.
13. **A replaced or removed signature cannot be deleted early.** It goes after
    15 days.
14. **Deleting any field in the Object Manager asks first,** and says how many
    files go with it. It is built on its own, before slice 5.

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
