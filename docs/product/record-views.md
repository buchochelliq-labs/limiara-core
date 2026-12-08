# Table, board and calendar views

**Status:** experimental. Board: [ADR 0037 §3](../adr/0037-sales-pipeline.md).
Calendar: issue #357, part of the field service work (#355).

Every object home, at `/o/{object}`, lists its records as a **Table**. Two
more views are offered when the object's fields allow them, and each
member's choice is remembered per object on that device:

| View | Offered when | Shows |
| --- | --- | --- |
| Table | Always | Records by name, 50 a page. |
| Board | The object has a readable single-value picklist (its path field first) | One column per value, 25 cards a column at a time. |
| Calendar | The object has a readable, indexed date or date-and-time field | Records on the days of that field. |

The search box and the **Show** filter (active, archived or all records)
apply to every view. The recycle bin is always a table.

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

**Today**, **Previous** and **Next** move between periods. The entry
title is the record's name, shown as text; choosing it opens the record.

### Dates, times and the locale

Days and times are shown in the member's time zone, the browser's, as
every date and time in the web app is, and the calendar says which zone
that is. Daylight-saving changes never move an entry to another day.

The first day of the week, the 12- or 24-hour clock, and month and day
names come from the member's locale through the browser's `Intl` support
(its week information, with a fallback by region where a browser has
none). The calendar's own words are whole sentences with named values and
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

The **+** button on a day (or an hour) opens the usual **New** form with
the date field filled in: the day for a date field, the hour, or 09:00 in
the month view, for a date-and-time field.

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

- Entries show their start only. An end date-and-time (such as an Event's
  `ends_at`) is not drawn as a span, and moving an entry does not move its
  end, because object metadata does not yet say which field ends which.
  A validation rule that compares the two reports its message when a move
  breaks it.
- Date fields that are not indexed, formula dates and roll-ups are not
  offered.
- Recurring entries, several objects on one calendar, and resource
  (per-person or per-team) calendars.
