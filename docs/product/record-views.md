# Table, board and calendar views

**Status:** experimental. Board: [ADR 0037 §3](../adr/0037-sales-pipeline.md).
Calendar: issue #357, part of the field service work (#355).

To learn the views step by step, read
[Calendar, tables and boards](../guide/using/calendar-tables-boards.md).

Every object home, at `/o/{object}`, lists its records as a **Table**. Two
more views are offered when the object's fields allow them, and each
member's choice is remembered per object on that device:

| View | Offered when | Shows |
| --- | --- | --- |
| Table | Always | Records by name, 50 a page. |
| Board | The object has a readable single-value picklist (its path field first) | One column per value, 25 cards a column at a time. |
| Calendar | The object has a readable, indexed date or date-and-time field | Records on the days of that field. |

The search box and the **Show** filter (active, archived or all records)
apply to every view. Deleted records are not in a list: **Recycle
bin** opens the workspace's one recycle bin with the object's type chosen.

## The recycle bin

`/recycle-bin` lists the deleted records of every object that the member may
see ([ADR 0056](../adr/0056-one-recycle-bin.md)): a table, or rows on a phone,
each with its type, who deleted it and the day it is kept until. It is in the
menu beside Settings, and in More on a phone. The member can search by name,
filter by type (`?type={object}`) or to their own deletions, and sort.

[Undo a mistake](../guide/using/undo-and-recycle-bin.md#you-deleted-something) shows
how to restore. A restore of several puts links between the records back in order.
What could not be restored stays selected, with the reason, and the restore goes on
while the member opens other pages, until they switch workspace or sign out. On a
phone the page works from the device's own copy, offline too.

Members who may modify every record (`records.modify_all`) can also remove
records before their day, except on a synced phone:

- **Delete for good**, while selecting, first says what would go: up to five
  names, the number of records in all, and those linked to them.
- **Empty bin** is for the whole bin, whatever the page shows, and is not offered
  while a search or filter is on. It says how many records would go, how many
  of those the list does not show, and what stays.

Neither can be undone, so Cancel has the focus. If more would go than the
question said, or the bin changed since, the page asks again with the new
number. Both show how far they are,
go on while the member opens other pages, and then say what stayed and why.

## Rows and swipe actions on a phone

On a phone (48rem wide or less) the Table view lists records as rows: the
record's name, its first two readable values, and its path value as a
badge. Choosing a row opens the record. A row swiped to the right shows
**Call**, **Navigate** and the completing value (such as **Done**); swiped
to the left it shows **Reschedule** and **Delete**. Each row's **•••**
button opens a menu with the same actions, so no one has to swipe:
keyboard and screen reader users use the menu, which takes arrow keys,
Home, End and Escape.

The actions come from the object's metadata and the member's rights,
never from the object's name:

| Action | Offered when | Does |
| --- | --- | --- |
| Call | The record has a phone number in a field the member can read | Opens a `tel:` link with the stored international number. |
| Navigate | The record has an address in a field the member can read | Opens directions to it in Maps, from wherever the member is. Only opening the link sends the address. |
| Done | The object's path field has exactly one active positive closing value, the record is not closed, and the member may change the field | Saves that value as an ordinary record update. When a rule needs more values to close, the record form opens with the value set, as the path's closing values do. |
| Reschedule | The object declares a schedule field (`calendar_start`, [ADR 0041 §4](../adr/0041-field-service.md)) the member may change, and its end field (`calendar_end`) too when it declares one | Opens a date (and time) dialog and saves it as an ordinary record update; a declared end moves by as much as the start, in the same save, so the record keeps its length. |
| Delete | The member may delete the object's records | Asks first, saying how long it can be restored (15 days; in a workspace kept only on a device, until the day the recycle bin shows), then moves the record to the recycle bin. |

Every write goes through the objects API as the member, with the record's
version: permissions, sharing, field-level security, validation, history
and audit apply as to any other edit, and a refusal is shown with the
server's reason.

Only a sideways drag is a swipe: the row leaves vertical movement to the
browser (`touch-action: pan-y`) and decides after the first 10 pixels,
taking the gesture only when it moved more across than down. Past half its
actions the row stays open; one row is open at a time, and a tap anywhere
else closes it. Dragging well past the leading actions runs the first one,
only when it is a link (Call or Navigate); a write always takes a second
tap, and Delete always asks. With reduced motion the row does not slide.
Each action is at least 88 pixels wide and the row's height tall.

## Calendar

When an object has several date fields, a **Date field** picker chooses
which one the calendar shows. Only indexed fields are offered, because the
calendar asks the record query language for just the shown days, and the
query language filters on indexed fields only. An administrator who wants
another date field on the calendar marks it as indexed in the Object
Manager.

On wider screens the calendar has three ranges:

- **Month**: whole weeks around the month, up to three entries a day, with
  a link to the rest in the day view.
- **Week** and **Day**: an hour grid for a date-and-time field, opening at
  07:00; a date field shows one all-day row.

On a phone (48rem wide or less) the calendar is an agenda: a strip of the
week's seven days with today selected, and below it the selected day and
the days that have entries. Choosing a day in the strip selects it.

### Entries that end

An object can say which of its fields holds when a record starts and which
holds when it ends: a plugin names them in its manifest (`calendar_start`
and `calendar_end`), as Field Service's visits name their scheduled start
and end, and an administrator chooses them for a workspace's own objects in
the Object Manager, under **Start and end** on the object's page. The start
is a date or date and time field, the end another field of the same type,
and either can be None; clearing the start clears the end. The calendar
offers indexed fields only, so the page says when the chosen start is not
indexed. A field cannot be deleted while it is the start or the end. When
the calendar shows the start field, each entry shows its time from start to
end, such as "14:00 – 16:30", or the day it ends when that is a later day.
In the week and day views an entry runs down the hours it covers, from its
start minute to its end, and entries that overlap sit side by side. An
entry that runs over several days is shown on every day it covers, in
every view: on its first day it runs to the bottom of the day and says when
it ends, and on each later day it runs from midnight, with a dashed edge,
and says "to" when it ends. One that started before the shown days and is
still going is shown too when the end field is indexed, since the calendar
filters on it (visits' Scheduled end is, from Field Service 0.1.3). Dragging a later day's piece moves the whole entry
by as many days, keeping its times.

In the week and day views, an entry's bottom edge can be dragged to change
when it ends, to the quarter hour, from a quarter hour after its start up to
midnight. With the keyboard, focus the edge (its label is "Change when …
ends"), press the up and down arrow keys to move the end a quarter hour at a
time (past midnight too), then Enter to save or Escape to leave it. Only the
end changes, through the ordinary record update; the edge is offered when
the member may change both the start's and the end's fields.
An entry over several days has its edge on the piece for its last day,
where a drag keeps the end on that day: from a quarter hour after its
midnight up to the next one.

**Today**, **Previous** and **Next** move between periods. The entry
title is the record's name, shown as text; choosing it opens the record.

### Dates, times and the locale

Days and times are shown in the member's time zone, the browser's, as
every date and time in the web app is, and the calendar says which zone
that is. Daylight-saving changes never move an entry to another day.

The first day of the week, the 12- or 24-hour clock, and month and day
names come from the member's locale through the browser's `Intl` support
(its week information, with a fallback by region where a browser has
none). The first day of the week differs from that in two cases: it is
Monday in Portuguese, whatever the region, and Monday in every language
where the region is Portugal (ADR 0042 §7). The region is the one the
browser's language names; on the iPhone that is not always the Region
chosen in iOS Settings. The calendar's own words are whole sentences with named values and
plural forms, ready for translation. Its layout uses logical (start and
end) properties, so in a right-to-left page the grid, the
previous and next arrows and arrow-key navigation follow the reading
direction.

### Keyboard and screen readers

Month, week and day are grids with column headers (and row headers for
hours). One day is in the tab order: arrow keys move between days (and
hours), **Home** and **End** go to the start and end of the week, **Page
Up** and **Page Down** change the period, and **Enter** on a day starts a
new record there. The focused day has a visible outline, today is marked
as the current date, and each day announces how many entries it has.

### Moving and creating entries

Drag an entry to another day, or to another hour in the week or day view,
to reschedule it. A drop on a day keeps the entry's time; a drop on an
hour keeps its minutes. Keyboard and touch users get the same through the
entry's **Move** button, which opens a dialog with a date (and time)
input.

Every move is an ordinary record update with the record's version: the
record's permissions, sharing, field-level security, validation rules,
field history and audit apply as to any other edit. When the update is
refused, the entry goes back where it was and the calendar shows the
reason the server gave, such as a validation rule's message. When the date
field is read-only for the member, entries cannot be dragged and have no
Move button.

For an entry that ends, a move takes the end along in the same update, as
far as the start moved, so the entry keeps its length: a date moves by
whole days, a date and time by the exact time between, so an hour's visit
stays an hour across a daylight-saving change. The Move dialog says so.
When the member may read the end but not change it, entries cannot be
moved, so the end is never left behind. When the member cannot read the
end, field-level security leaves it out, and the calendar shows and moves
the start alone.

The **+** button on a day (or an hour) opens the usual **New** form with
the date field filled in: the day for a date field, the hour, or 09:00 in
the month view, for a date-and-time field. For an object whose entries end,
the end is filled in too: an hour after the start, or the same day for a
date field.

### Limits

The calendar loads the shown days 200 records at a time and shows at most
600 entries in one view; past that it says some are not shown, and a
shorter range or a search shows the rest.

The calendar works the same in a local workspace on a phone and on a
device's synced copy of a server workspace: the device's engine answers
the same record query and saves moves and new records itself, with the
same validation rules, field-level security and history. A synced device
sends them to the server on its next sync.

### Not yet

- Other first-party objects declaring their start and end (such as the
  Event's `starts_at` and `ends_at`).
- Date fields that are not indexed, formula dates and roll-ups are not
  offered.
- Recurring entries, several objects on one calendar, and resource
  (per-person or per-team) calendars.
