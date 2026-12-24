# 0056: One recycle bin for the whole workspace

## Status

Proposed (2026-12-24). Nothing here is built.

Asked for by the product owner: a generic recycle bin like Salesforce's, "across the
entire workspace". Builds on ADR 0014 §5, 0025 §4, 0035 (G2, G3) and 0055 §5, whose
removal date for phone-only workspaces merges first.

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
  Restore that fails with `records.master_deleted`.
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
Salesforce's two bins become one.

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
  The type filter names only types with a row the member can see, and "3 linked
  records" counts only those they can read.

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
| `POST .../recycle-bin/delete` | The same, deleting for good |
| `POST .../recycle-bin/empty` | One batch, and whether more remains |

`GET .../recycle-bin` and `/told` stay as ADR 0055's date and notice.

**The menu.** The contribution endpoint gives a "Recycle bin" entry, marked as
belonging with the workspace, to members who can read any object. The shell puts it
beside Settings: at the foot of the rail, and in the menu and More on a phone. It
never takes a place in the tab bar by itself.

### 3. Listing across objects

One statement reads the bin, not one for each object, with the sharing rules in it
(all rows, by owner and share, or through the master), so pages are full and no row is
dropped afterwards.

- **Sorts:** deleted last first (the default), next to be removed, and name, each with
  a keyset cursor ending in the record's id. **Search** finds text in the name, as an
  object's list does.
- **New in both stores:** a `deleted_by` column, set by a delete and its cascade and
  cleared by a restore, filled from history where it can be; otherwise the row leaves
  the name out. Partial indexes on the bin by name and by deleter. Query-plan tests
  hold both stores to them.
- **The wire** carries `deleted_by` to synced phones; an older server sends none.

### 4. Linked records and restoring

- **Deleted with its master:** no row of its own. The master's row says "and 3 linked
  records", and restoring it brings them back, as ADR 0025 does. A record waiting for
  another deleted master stays, as today. Only master-detail cascades: Field Service
  refuses to delete a job that has visits, so those are rows of their own.
- **A detail deleted by itself, whose master was deleted later,** has a row saying
  "Belongs to Boiler cover, also deleted", with "Restore both". If the member may not
  restore or read that master, the row says only that something it belongs to is
  deleted, with no name and no button.
- **Restoring several** runs masters first, each record in its own transaction, so one
  failure stops nothing else. The page then says "4 restored, 1 could not be", and
  keeps each failure selected with its reason: a unique value now taken, changed
  since, no longer allowed. Each restore otherwise behaves as an undelete does today.

### 5. Deleting for good, and emptying

- **Who:** members with `records.modify_all`, as in Salesforce. For others the bin is
  a safety net that they cannot cut. On a phone-only workspace its one member holds
  it.
- **It asks first,** naming up to five records and how many linked ones go, and says
  it cannot be undone. The button says "Delete for good"; Cancel has the focus. If
  backups exist, it says they still hold the records.
- **What goes** is what the purge removes: the record, its details, index and search
  terms, shares, history, change log and kept links, and its photos and signatures as
  ADR 0055 §5 erases them. The purge's own code does it, given the chosen records and
  versions, so one restored meanwhile is left alone.
- **What stays:** audit entries and events. A new audit entry,
  `records.recycle_bin.deleted_for_good`, names the member and the records, and
  `record-purged` events follow as for a purge.
- **Empty bin** takes everything in the bin when the question was asked; what is
  deleted later stays. The question gives the count, which hides nothing from someone
  who sees every record. Records of deleted objects, which cannot be restored, go too,
  on a line of their own. The page asks for batch after batch of 100 and shows
  progress. If it is closed the rest stays, and Empty carries on another time. It is
  not offered while a filter is on; select all shown instead.
- **Synced phones** drop the records at their next sync, through the revocation set,
  as after a purge. A restore still queued on one is refused and shown among its
  conflicts.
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
can be restored, but not deleted for good: the page says to turn the feature on first.
It shows no removal day.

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
   times, and a feature turned off; query plans; the wire with an older server.
2. **The page.** List, search, filter, sort, restore one or many, the menu entry, the
   notice's link, and the per-object bins leading here. *Tests:* masters first,
   partial failures, a version changed meanwhile; every state of §8, focus and
   announcements, in both languages at 390 points.
3. **Delete for good and Empty.** *Tests:* refused without the permission; a restore
   racing it; the cut-off; audit and events; a synced phone dropping the records; a
   tied record refused. Photos join with whichever of this and ADR 0055 slice 1 lands
   second.

## Alternatives considered

- **Two bins, as Salesforce has:** a filter does the same in one place.
- **Merging each object's list:** many queries for each page.
- **A separate bin table:** a second copy of the truth to keep right.
- **Members deleting their own for good:** a record and its history could be gone
  before anyone noticed.

## Consequences

- Members see what colleagues deleted, among records they could already read.
- Each object's bin loses its extra columns; the name must be enough.
- An administrator can remove records sooner than 15 days; the audit entry is then the
  trace.
