# 0056: One recycle bin for the whole workspace

## Status

Accepted (2026-12-24). All three slices are built (the page's part of slice 3
with `ab41660`), with the points under [As built](#as-built). The product
owner approved the screens and the points under [As decided](#as-decided).

Asked for by the product owner: a generic recycle bin like Salesforce's, "across the
entire workspace". Builds on ADR 0014 §5, 0025 §4, 0035 (G2, G3) and 0055 §5, whose
removal date for phone-only workspaces, with the purge passing over features turned
off, merges before slice 1. The photos of ADR 0055 need not.

## Context

What the code does today, checked on 2026-12-24:

- **Each object has its own bin,** a switch on its list. To find a deleted record, a
  member must know which object it was. Nothing lists them all.
- **Restore is one record at a time.** There is no way to delete for good, nor to
  empty a bin; only the purge removes records, after 15 days.
- **Who deleted a record is not kept on it.** `updated_by` is the deleter at first,
  but later system edits in the bin replace it, such as a rename when an object's name
  rule changes. History has the name only where the object tracks history.
- **A detail is hidden once its master is deleted.** `rights_on` gives no right on it,
  while the object's bin still lists it to those who can see the master, with a
  Restore that answers `NotFound`. Only members who may change every record get
  `records.master_deleted`.
- **Restoring in the wrong order loses links.** Delete Y, which clears X's link to it,
  then X. Restoring Y first skips the link, since X is still in the bin, and forgets
  it.
- **A restore queued on a synced phone can vanish.** After a purge a sync asks for the
  revocation set before it pushes, and `forget_remote` keeps the member's field edits
  only. This fault exists today.
- Both stores already index a workspace's deleted records by deletion time.

### What Salesforce does

Salesforce's help pages could not be opened from here: they load their text from an
address this environment blocks. The points below come from a search engine's summary
of those pages, and need checking against them:

- One bin, opened from the App Launcher, showing the member's own deletions;
  administrators can switch to the Org Recycle Bin. It sorts and filters, and restores
  or deletes the selected items
  ([use](https://help.salesforce.com/s/articleView?id=xcloud.recycle_bin_use.htm&type=5),
  [manage](https://help.salesforce.com/s/articleView?id=xcloud.recycle_bin_manage.htm&type=5)).
- Items stay 15 days; the exact time they go is not guaranteed (same pages).
- Restoring one's own needs Read. Seeing others' deletions, and deleting for good,
  need Modify All Data. "Empty Org Recycle Bin" runs one at a time (manage page).
- A detail deleted with its master is not listed; restoring the master brings it back
  ([article](https://help.salesforce.com/s/articleView?id=000386040&type=1)).
- Deleted reports and dashboards go to the bin too
  ([article](https://help.salesforce.com/s/articleView?id=000384591&type=1)).

Not confirmed: any size limit, whether search goes beyond the name, and what happens
to custom objects, fields, files and list views.

## Decision

### 1. One page, and who sees what

`/recycle-bin` lists every deleted record of every object in service, the workspace's
own objects and every feature's, whoever deleted it. "Deleted by me" is a filter.

- **A member sees a deleted record if they could read it were it live:** object
  permission, then ownership, reporting line and shares. Members with
  `records.view_all` or `records.modify_all` see all. Deleting a record gives no right
  to see it.
- **A detail follows its master, also when the master is in the bin.** This read rule
  is new and used by the bin only.
- **Restore is offered where the member may delete the record,** as today. Other rows
  have no button.
- **A row shows** the record's name, its type, who deleted it, and the day it is kept
  until. No other field is read, so no protected field can show. A name is already
  readable by all who can read the record.
- **Nothing hints at hidden records.** The page gives no total and no "others hidden".
  The type filter names only types with a row the member can see, and a row's "3
  linked records" counts only those they can read. Ids that are unknown, unreadable,
  of another type or of another workspace all answer the same `not_found`.

The per-object bins become this page with the type chosen:
`/recycle-bin?type={object}`. The old address leads there. The list route's
`status=deleted` stays for API clients.

### 2. It belongs to the engine

The routes live in `platform-objects-http`, so a server and a phone answer alike.
Every label comes from object definitions, no business object is named, and no plugin
declares anything.

| Route | Answers |
| --- | --- |
| `GET .../recycle-bin/records` | A page of rows: `type`, `search`, `deleted_by=me`, `sort`, `cursor`, `limit` |
| `GET .../recycle-bin/types` | The types with a row the member can see |
| `POST .../recycle-bin/restore` | One outcome for each of up to 100 records |
| `POST .../recycle-bin/delete/preview` | How many linked records go with each of them |
| `POST .../recycle-bin/delete` | One outcome for each, deleting for good |
| `GET .../recycle-bin/empty` | The cut-off and the count for the question |
| `POST .../recycle-bin/empty` | One batch, and where the next starts |

`GET .../recycle-bin` and `/told` stay as ADR 0055's date and notice.

**The menu.** The contribution endpoint gives a "Recycle bin" entry, marked as
belonging with the workspace, to members who can read any object. The shell puts it
beside Settings: at the foot of the rail, and in the menu and More on a phone. It
never takes a place in the tab bar by itself.

### 3. Listing across objects

One statement reads the bin, not one for each object, with the sharing rules in it
(all rows, by owner and share, or through the master), so no row is dropped
afterwards.

- **The work follows what the member can see,** never the size of the bin: rows are
  found from their owner, shares and masters, through a partial index on the bin by
  owner, for the list, the types and the search, which finds text in the name. A
  search reads at most 5,000 visible rows a request, then answers what it found and a
  cursor, and the page carries on. A cursor never holds a hidden row's place.
- **Sorts:** deleted last first (the default), next to be removed, and name, each with
  a keyset cursor ending in the record's id.
- **New in both stores:** a `deleted_by` column, set by a delete and its cascade and
  cleared by a restore. Existing rows are filled only from the entry of their latest
  deletion, in history or else in the audit log; without one the row leaves the name
  out. Partial indexes on the bin by name and by deleter.
- **The wire** carries `deleted_by` to synced phones; an older server sends none.

### 4. Linked records and restoring

- **Deleted with its master:** no row of its own while the record in `deleted_with` is
  itself in the bin and the member can see it there, since that row speaks for both.
  A member who could read the detail but cannot see that record gets a row for the
  detail, which says only that something it belongs to is deleted: decision 1 below
  comes before keeping the list short. Once that record is back, a detail left behind
  has a row.
  Otherwise a detail whose feature was off when its master was restored would be
  purged unseen: `restore_details` passes over it and leaves `deleted_with` set. The
  master's row says "and 3 linked records", and restoring it brings them back, as ADR
  0025 does. A record waiting for another deleted master stays, as today. Only
  master-detail cascades: Field Service refuses to delete a job that has visits, so
  those are rows of their own.
- **A detail deleted by itself, whose master was deleted later,** has a row saying
  "Belongs to Boiler cover, also deleted", with "Restore both". The master is named
  only if the member may read both it and the master-detail field, which can have a
  `read_permission`. Otherwise, or if they may not restore it, the row says only that
  something it belongs to is deleted, with no name and no button.
- **Restoring several** runs the latest deleted first, and a record's own master
  always before it, so links come back (see Context). The page sends larger selections
  in that order too. Each record has its own transaction, so one failure stops nothing
  else. The page then says "4 restored, 1 could not be", and keeps each failure
  selected with its reason: a unique value now taken, changed since, no longer
  allowed. It also says how many links were not put back. Each restore otherwise
  behaves as an undelete does today.

### 5. Deleting for good, and emptying

- **Who:** members with `records.modify_all`, as in Salesforce. For others the bin is
  a safety net that they cannot cut. On a phone-only workspace its one member holds
  it.
- **It asks first,** naming up to five records, and says how many linked ones go:
  every detail the purge would take, junction records and those deleted separately
  included. It says it cannot be undone. The button says "Delete for good"; Cancel has
  the focus. If backups exist, it says they still hold the records.
- **What goes** is what the purge removes: the record, its details, index and search
  terms, shares, history, change log and kept links, and its photos and signatures as
  ADR 0055 §5 erases them. The purge's own code does it. `purge_batch` has no version
  check and names no actor today; slice 3 adds both, so a record restored meanwhile is
  left alone.
- **What stays:** audit entries and events. A new audit entry,
  `records.recycle_bin.deleted_for_good`, holds the member's and the records' ids, not
  names, and `record-purged` events follow as for a purge.
- **Empty bin** first asks the server for a cut-off and a count, which hides nothing
  from someone who sees every record. The count is made again before anything is
  deleted; if it differs, the page asks again. What is deleted after the cut-off
  stays. Records of deleted objects, which cannot be restored, go too, on a line of
  their own. The page asks for batch after batch of 100 and shows progress. Each batch
  starts after the last record looked at, so a hundred that must stay (§7) do not stop
  it. If it is closed the rest stays, and Empty carries on another time. It is not
  offered while a filter is on; select all shown instead.
- **Synced phones** drop the records at their next sync, through the revocation set,
  as after a purge. A restore still queued on one is noted before the record is
  forgotten, and the member is told that a restore could not be done. The notice names
  no record, since the phone cannot tell a purge from access taken away.  This also
  mends the fault in Context.
- **Backups are not rewritten.** Restoring an older one brings the records back, until
  that backup is rotated out.

### 6. The day a record goes

On a server it is 15 days after the deletion, or up to a purge pass later. On a
phone-only workspace it is that day or ADR 0055's removal date, whichever is later;
with no date yet, the row says "No removal date yet". The notice on Home links to this
page once, instead of to each bin, still naming each type and its count.

### 7. Features turned off

Records of a turned-off feature are not listed and are not purged, and Empty leaves
them. They come back to the bin with the feature. A listed record tied to such records
can be restored, but not deleted for good: members with `records.modify_all` are told
to turn the feature on first. It shows no removal day, and only they see why.

### 8. States and access

- **Loading, failed and denied** look as on other pages. **Empty** and **nothing
  found** differ; the second offers to clear the filters.
- **Offline:** a phone-only workspace works in full. A synced phone lists and restores
  what it holds and says so; a restore is queued. Deleting for good and Empty need the
  server (`sync.server_only`) and are not shown there in the first version.
- **Keyboard and VoiceOver:** a table on wide screens and a list on phones. "Select"
  turns rows into labelled checkboxes, so nothing depends on a swipe or long press.
  Each button names its record. The count selected and each result are announced.
  Focus goes to the next row after a restore, to the heading when none is left, and
  back to the button after Cancel.

### 9. What else can be deleted in a workspace

| What | A bin today | Recommended |
| --- | --- | --- |
| Records of every object, notes and activities included | Yes, one for each object | First version |
| People and organisations of a workspace not yet moved to the engine (ADR 0035) | Yes, their own | Not listed until the move; the page says where they are |
| Photos and signatures removed from a record (ADR 0055) | Designed, on the record | Stay on the record; they need its field to go back to |
| Reports | No, deleted at once | Later, first of these, as Salesforce keeps them; needs a soft delete |
| Dashboard layouts and personal cards | No | No: personal and quick to make again |
| Validation rules, automations, quick actions | No | Later, with objects and fields |
| Objects and fields of the workspace | Marked deleted, no way back | Later, for administrators, in Object Manager: bringing back a type is more than a row |
| Shares and unsent drafts | No | No |
| A whole workspace on a phone | No, asks for the owner's face or passcode | No: outside any workspace |

## Slices

Each is mergeable alone, on PostgreSQL and SQLite.

1. **The engine's list.** `deleted_by`, indexes, the bin's read rule, the list and
   types routes. *Tests:* the store conformance suite on both stores for each sharing
   rule, hidden records and counts, details of deleted masters, cursors with equal
   times, a master field the member may not read, a detail left behind by a feature
   turned off and on, and the same `not_found` for all four kinds of id; `deleted_by`
   filled after a delete, restore and delete; query plans, with a member who sees few
   rows of a large bin; the wire with an older server.
2. **The page.** List, search, filter, sort, restore one or many, the menu entry, the
   notice's link, and the per-object bins leading here. *Tests:* the X and Y of
   Context sent in either order, masters before details, skipped links reported,
   partial failures, a version changed meanwhile; every state of §8, focus and
   announcements, in both languages at 390 points.
3. **Delete for good and Empty.** *Tests:* refused without the permission; a restore
   racing it, and one restored and deleted again; the cut-off, a changed count and a
   first batch full of records that stay; the count against what went; audit and
   events; a synced phone dropping the records and telling of its queued restore; a
   tied record refused. If ADR 0055's photos are in by then, this slice erases them;
   if not, their slice does.

## Alternatives considered

- **Two bins, as Salesforce has:** a filter does the same.
- **Merging each object's list:** many queries for each page.
- **A separate bin table:** a second copy of the truth to keep right.
- **Members deleting their own for good:** a record and its history could be gone
  before anyone noticed.

## Consequences

- Each object's bin loses its extra columns; the name must be enough.
- An administrator can remove records sooner than 15 days; the audit entry is then the
  trace.

## As decided

By the product owner, 2026-12-24, with the screens:

1. **Members see what colleagues deleted,** if they could already read it.
2. **Only administrators delete for good and empty the bin.**
3. **Deleted reports come later,** not in the first version.
4. **Synced phones only restore at first,** with no deleting for good.
5. **The page sits beside Settings,** and never becomes a tab by itself.

## As built

### Slice 1: the list

Where the text above left a choice open or could not be followed to
the letter:

- **Two deleted masters.** A detail with two masters in the bin names neither
  and offers no button, since restoring one would not bring it back. Once one
  is restored from its own row, the detail names the other.
- **The master is named only with "Restore both":** when the member may
  restore the detail as well as the master.
- **A detail deleted with a record the member cannot see** has a row of its
  own. Two masters make this possible: the first decides who reads the detail,
  and the second can be someone else's private record. The same rule decides
  the types and the search, and a filter by type does not change it. It also
  covers a master whose own feature is off, which has no row.
- **Such a detail can have no date and no reason for it.** It shows
  `kept_until: null` when something else tied to the hidden master belongs to
  a feature that is off, since the purge then keeps them all. The member is
  not told why, as that would tell of the hidden record, and any date would
  be false.
- **`deleted_by` is not one of the standard fields of ADR 0014.** Those are on
  every record resource, and contacts from before the object engine answer no
  deleter. Like `owner` and `notes`, it belongs to the object routes.
- **The upgrade works out who deleted what before it locks the records.** A
  record deleted again meanwhile keeps no name, and neither does one first
  deleted between the two.
- **More partial indexes** than §3 names: by object and name, and on SQLite by
  object and deletion time. An object whose every record a member reads is
  listed from its own part of the bin, so records of other objects cost
  nothing.
- **Only members who see everything walk the whole bin.** They have no hidden
  rows for the time to tell of. "Deleted by me" walks what the member
  deleted, which they know.
- **A synced phone cannot tell that a feature is off** on the server from an
  object the member lost, so it shows the day after 15 days for a record §7
  keeps longer.
- **Records in the bin before the upgrade** name their deleter on the server,
  not on synced phones until the record next changes: the upgrade writes no
  change for them.

### Slice 2: the page

- **The menu entry is the shell's own.** Slice 1 left it out of the
  contribution endpoint, so the shell draws it in the places §2 names. It is
  offered as §2 says, to members who can read any object: where neither the
  navigation nor an app shows one, the shell asks for the member's objects,
  and asks again if that failed.
- **Restoring several sends one undelete for each record,** in the order of §4,
  instead of one `POST .../recycle-bin/restore`, which is not built. The
  outcomes are the same: each record already had its own transaction.
- **A master that is not on the page yet is restored first.** Its deletion time
  is not in the answer, so it cannot take its exact place among the others.
- **A record nobody chose is counted.** Selecting a detail also restores its
  master, so the page says "1 selected, and 1 it needs", and the button counts
  both.
- **The unnamed reason is wider than "deleted".** The answer is the same when
  what a record belongs to is hidden by a feature turned off, so the row says
  "Cannot be restored now: something it belongs to is deleted or unavailable",
  and a refused restore says the same. Members told `feature_off` for the row
  also read that turning the feature on may help.
- **The list is read again after a restore when something else in it can have
  changed,** as far as it was shown: after a refusal, or where a record that
  came back frees others. The next try then has the record as it is now.
- **Leaving the page does not stop a restore.** The member asked for it, and
  what fails is still in the bin, so the rest is finished while they are on
  other pages of the workspace. Switching workspace or signing out stops it
  before the next record, as does "Stop" on the page, and a session that ended
  stops it at once, and so does another member signing in in another tab. The
  page says how many are left, and keeps them selected.
- **One restore runs at a time in a workspace.** A member who comes back to the
  page finds it busy, with how far the restore is and a way to stop it. What it
  did is told when they are back, once.
- **An answer that never came is not a failure.** The page looks whether the
  record is still in the bin. If not, it says that the record may have been
  restored; if that cannot be told either, it says so. A record still there may
  be restored yet, when something on the way gave up before the server did, and
  the page says that too. It waits half a minute for an answer. A restore of
  several then stops, and keeps the rest selected, also when the server says
  that it is unavailable: the record may come back yet, and if one it links to
  came back first, the engine would forget that link. A refusal stops nothing.
- **A workspace kept only on a phone** promises no 15 days on the page, since
  its records go from its own date (ADR 0055 §5): the page points to the day
  on each record. *(2026-12-25: the question before a delete does so too.)*
- **A record archived before it was deleted** comes back archived, and the page
  says so once it is back. The bin does not show it before.
- **A search that finds little stops** after about 20 requests, says that there
  is more to look through, and offers to keep looking.
- **The removal notice** counts each type and has one link, to the page.
- **People and Organisations not yet moved to the engine** are named on the
  page, with where to restore them (§9).

### Slice 3: deleting for good and emptying

The engine and its routes:

- **A question of its own.** §5 has the page say how many linked records go,
  "every detail the purge would take", while a row's `linked` counts fewer:
  only those deleted with it that the member may read. So
  `delete/preview` counts them, and `delete` takes each number back. More
  than were shown leaves the record in the bin; fewer is fine.
- **In person.** `records.modify_all` is not enough by itself: the engine
  also asks that the member is there, in a browser session or on the phone
  that alone keeps the workspace, as the host that verified them says. An API
  client, a device's token, an assistant and a job are refused.
- **The records, not only their number, must be the ones counted.** A number
  can agree by chance: a deletion under way at the question commits later
  with a moment before the cut-off, while another record is restored. So the
  question comes with a fingerprint, a digest over the workspace, the cut-off
  and the internal id and version of every record in the count. The first
  batch must bring it, and removes nothing when the bin answers to another.
  Those ids hold 74 random bits, and the only one an answer carries is the
  last that a batch looked at, in its cursor. So nobody can try out which
  records a fingerprint stands for: it says no more than the counts beside it.
- **Every later batch holds on to what the one before left.** Its cursor
  carries the fingerprint of the records that remained when that batch
  committed, with the engine's own edits to them, so the client has nothing
  more to keep. Any change since stops it with `recycle_bin.changed`: a
  restore too, though it only leaves fewer, and the 15-day purge taking some.
  The member is asked again about what is there. That is dearer to them than
  letting a restore pass, and it leaves no case where a record goes that no
  question counted.
- **While a batch runs,** whatever it takes, and whatever it leaves, must
  have been in the count it began with. One transaction holds the count and
  the removal, and is undone otherwise. A record restored while it runs is
  simply not among what is left.
- **Emptying can end with records left.** Those that keep each other in the
  bin (below) were counted, so the last batch says `remaining` with no next
  cursor.
- **A link set meanwhile stands.** Removing a record clears the links to it
  from records that stay, and only while they still point to it: a member
  who chose another one keeps their save. This holds for the 15-day purge as
  well.
- **A chosen detail goes as it was shown, or keeps its master.** When the
  answer says that a chosen detail stays, its master chosen in the same
  request stays too, with `recycle_bin.linked_changed`, whichever is named
  first. The question says the same.
- **A batch holds 100 records, or more when the last of them has details.**
  A record and its details go in one transaction, so that a page closed half
  way leaves no master that can be restored without them. The size of that
  transaction is the number of its details, as in the purge. For the same
  reason a detail waits for a master further on in the bin.
- **A detail deleted after the cut-off** keeps its master, whose removal would
  take it, and both stay. So does a detail in use, which a master in the bin
  should not have.
- **A master the administrator is not shown.** They may read every record, so
  only two things hide one: a feature turned off, which keeps the detail too,
  and a deleted object. A detail that went with a record of a deleted object
  is counted as a record of its own, not among the linked. Nothing is
  removed on account of a master that cannot be chosen.
- **A clock set back** on a phone-only workspace leaves records whose
  deletion lies ahead of the cut-off for another time.
- **Records a synced phone cannot restore** are counted whenever a record
  with a restore waiting leaves it, also when only access was taken away. A
  master restored with its details counts as one.
- **Photos and signatures** go with their records, through the same store
  function as the purge's: their keys in the transaction, their files and
  thumbnails after it. A lock, a close or deleting the workspace cuts a batch
  on a phone short, which undoes it unless it had just committed (ADR 0055
  §5). A file that a live record
  stopped holding is not in the bin, and waits for its own 15 days.

The page:

- **Hidden, not disabled.** Only members with `records.modify_all` see "Delete
  for good", beside Restore while they select, and "Empty bin". A synced phone
  shows neither, as its server decides; a workspace kept only on a phone shows
  both. These members can also select a record that cannot be restored;
  Restore leaves it out of its own count.
- **The question counts everything that goes,** the linked records included,
  in its heading and on its button: "Delete 6 for good", where §5 has "Delete
  for good". When a linked record belongs to two of those chosen, or was
  chosen itself, the numbers beside the names would not add up, so one
  number for all of them is given instead. Records that cannot go are counted
  in the question, and get their reasons on the page.
- **More than 100 are counted in several requests,** which cannot tell that they
  count the same linked record twice. The question then says "up to".
- **Backups are mentioned on condition:** "If there is a backup from before, it
  still holds them." The page cannot tell on every host whether there is one.
- **Cancel, Escape, Back and a tap beside the question mean no.** It has a place
  of its own in the browser's history, so that Back leaves the page where it
  is. For the first 0.6 seconds taps count for nothing: the second of a
  double tap must not answer what the first one asked.
- **Asked again, never repeated by itself.** When more would go with a record
  than was shown, or the bin changed before it was emptied, the page asks once
  more with the new number. For records that stayed it does so only when the
  number is higher than the one shown: the server gives the same answer when a
  linked record is not in the bin, and the question would come back for ever.
  What the deletion did stays told, also when the new count fails. A member who
  was on another page meanwhile is told, and not asked.
- **A question belongs to its list.** Searching, filtering or another type gives
  up the count, and a question that is open goes with its list. Nor does one
  open while the phone's files are locked, as it would lie over their cover.
- **One run at a time,** restores included, with §4's rules for other pages,
  switching workspace and signing out. Stop is offered when there is more than
  one request to send, since one that was sent cannot be taken back. A
  request may take two minutes, as a hundred records each go with their own.
- **An answer that never came ends the run.** The page then asks the question
  again without showing it, which deletes nothing, and says what is no longer
  in the bin and "most likely deleted". An emptying is not resumed by itself.
  A lock may follow a batch that was already deleted, so the words after one
  promise no number of what is left.
- **Nobody knows who is signed in:** a restore goes on and finds out itself, a
  deletion stops.
- **A list that cannot be read again** is shown as it was only when nothing else
  of it can have gone. After an emptying, linked records that went, a lock or
  an answer that never came, the page says that it could not be loaded, with
  Try again.
- **A record "changed meanwhile",** and not "while you were looking at it": with
  more than 100, an earlier request of the same deletion may have changed it.
- **"Empty bin" is not offered while a search or a filter is on,** as §5 says, nor
  while the list is empty. What is left then can only be records the list
  does not show, which go after their 15 days.
- **After emptying it says what stayed and why,** from a new count: records tied
  to a feature that is off, and those deleted since the question or linked to
  one that was.
- **The count of restores a phone could not make** is on the Drafts page, with
  what else did not reach the server.
