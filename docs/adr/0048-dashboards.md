# 0048: Dashboards and widgets

## Status

Built in part (proposed 2026-12-21): personal arrangement and widgets (#463,
#466); dashboards beyond an app's Today are not built.
Builds on ADR 0027 (saved reports), ADR 0041 §5 (Today, built from
cards), ADR 0019 (the record query language), ADR 0017 (field history),
ADR 0016 (sharing), ADR 0011 (the platform UX direction and its
customisation layers), ADR 0005 (UI extension security) and ADR 0024
(Limiara on the device). It takes up the "dashboards of report
components" follow-up of ADR 0027 (#147).

Agreed in discussion (2026-12-21):

- Today's numbers ("Done today", "Today's visits", "Requests to assess")
  are **out-of-the-box widgets backed by a query**, and members can make
  their own and place them on the page, in the way Azure DevOps
  dashboards hold widgets over saved queries.
- **Everyone makes widgets for themselves.** Administrators can also put
  a widget on everyone's Today. A widget always runs as the person
  looking at it.
- **Pick and filter.** A widget's query is built by choosing an object
  and filters (Status is Done, Scheduled start is Today, Owner is me),
  with no query language to learn.
- **They are called widgets** in the app. A plugin's declared cards are
  its **built-in widgets**.
- **The phone first**: the one-person local workspace gets them first,
  as with the rest of field service; shared workspaces on the server
  follow.
- Not only volumes: charts, and trends over time such as **burn-up** and
  **burn-down**, belong in the catalogue.

## Context

ADR 0041 §5 made each app's home a page of cards that plugins declare:
a query and a presentation (`list`, `count`, `next`), answered by the
engine as the member. ADR 0027 added saved reports (a query, a chart, a
visibility), and administrators with `reports.manage` can add a
workspace-shared report to an app's Today as a card (`app_cards`).

What that leaves out:

- **Members cannot make their own.** Only a plugin or an administrator
  adds a card, and only a report can be added.
- **Nothing on the device.** A local workspace serves no reports, so it
  shows no report cards, and the phone is where field service is used.
- **No placing.** Added cards go after the plugin's, in a fixed order.
  Personal order and hiding live only in the browser's storage, so they
  do not follow the member to another device.
- **Volumes only.** A count can compare with one other period, but
  nothing shows change over time. The query language groups by plain
  fields, with no grouping by week or month, and field history (ADR
  0017) is read per record only.
- **Query text.** Reports are written in the query language, which most
  members will never learn.

## Decision

### 1. Terms

- A **dashboard** is a page of widgets. Each app's **Today** is its
  built-in dashboard; members may also have dashboards of their own, and
  administrators may share dashboards with the workspace (§5).
- A **widget** is a query and a way to show it (§3), with a size and a
  place on a dashboard (§6). It keeps no results.
- **Built-in widgets** are the cards a plugin declares
  (`[[dashboard_cards]]`, ADR 0041 §5), unchanged in the manifest. The
  manifest and API keep the name `dashboard_cards`; only the interface
  says "widget".
- A **saved report** (ADR 0027) stays the way to keep a query for reuse.
  A widget either holds its own query, made with the builder (§4), or
  shows a saved report. There is no second query model: a widget's own
  query is query-language text like a report's.

### 2. A widget runs as the viewer

As ADR 0027 §2 and ADR 0041 §5 already require:

- A widget's query is planned and run as the member looking at it, with
  sharing, field-level security and the workspace's time zone applied.
  Making or sharing a widget never widens what anyone sees.
- A widget whose query does not plan for the viewer (an object or field
  they cannot read) shows "You don't have access to this", never rows or
  a number.
- Widgets keep no results and no snapshots of records (but see §7 for
  counts kept for burn-down).
- The shell draws every widget with its own components from the engine's
  answer, as data. No widget runs a script, and a plugin's widget is no
  different (ADR 0005).

### 3. The widget catalogue

The first widgets, each a host component:

| Widget | Shows | Query |
| --- | --- | --- |
| Count | One number, with an optional comparison (yesterday, last week). | `SELECT COUNT()` |
| List | Up to ten records with up to three fields, each opening the record. | Records |
| Next | One record with its address and quick actions ("what to do now"). | Records, ordered |
| Bar, Line, Pie | A chart of a grouped count or total, with its table as the accessible alternative. | Grouped aggregate |
| Metric | One total, average, smallest or largest value. | Aggregate |
| Table | A saved report's rows. | Any |
| Burn-up, Burn-down | Change over time (§7). | Two date fields |

Count, List and Next are today's card presentations. Bar, Line, Pie,
Metric and Table are ADR 0027's charts, drawn by the same inline SVG
components and theme colours. Later widgets (a goal against a target, a
leaderboard, a calendar strip) join the catalogue the same way, as host
components; plugins declare widgets, never draw them.

### 4. Building a widget: pick and filter

**Add widget** walks through:

1. **What to show**, from the catalogue.
2. **Which records**: an object the member can read, then filters, each
   a field, a comparison and a value, with relative dates (Today, This
   week, Last 7 days) and "me" for owner and user lookups. The filters
   the field types allow are the same as the object home's.
3. **How**: for a chart, what to group by and what to total; for a list,
   the fields to show and the order; for a count, an optional comparison.
4. **A name**, then where to put it (§6).

The builder writes query-language text, which is what is kept and
checked (ADR 0027 §3). A widget made with the builder reopens in it. A
member who holds `reports.manage` may instead pick any saved report they
can see, or write the query, and a widget whose text the builder cannot
read back opens as text.

The builder is the first general filter builder in the web app; saved
list views (a follow-up in the roadmap) reuse it.

### 5. Whose dashboard, and who may change it

- **Personal**: every member may add widgets to any app's Today and make
  dashboards of their own. Only they see these, and only they change
  them.
- **Workspace**: a member who holds `reports.manage` may add a widget to
  an app's Today for everyone, after the plugin's built-in widgets (as
  report cards are added today, `app_cards`), and may share a dashboard
  with the workspace. Shared dashboards and workspace widgets are edited
  by members who hold `reports.manage`; everyone else sees them.
- **Each member arranges their own view.** On Today and on a shared
  dashboard, a member may reorder, resize and hide widgets for
  themselves without changing anyone else's. Built-in and workspace
  widgets can be hidden, not deleted, by a member; **Reset** brings back
  the shared arrangement.
- Arrangements are kept in the workspace, per member, not in the
  browser, so they follow the member to their other devices (replacing
  the browser storage used today).

Limits, as configuration with workspace overrides up to a ceiling (as
ADR 0046 §4.3 does for lookups): 20 personal dashboards a member, 30
widgets a dashboard, 10 workspace widgets an app (today's
`MAX_APP_REPORT_CARDS`).

### 6. Layout

- A dashboard is a grid of columns: one on a phone, two on a tablet,
  four on a wide screen. A widget is **small** (one column), **wide**
  (two) or **large** (two columns, double height); on a phone every
  widget is full width and keeps its order.
- **Arranging works like the phone's home screen** (decided 2026-12-21):
  - **Touch and hold** any widget, or choose **Edit widgets**, to start
    arranging. Every widget on the dashboard **jiggles**, as home-screen
    icons do, so it is plain that the page is being arranged.
  - Each widget shows a **remove button** in its corner: it deletes a
    widget the member made, and hides a built-in or shared one (§5).
  - **Drag** a widget to move it; the others make room as it passes.
    Each widget also has **Move up** and **Move down** buttons and a size
    control, so arranging never needs dragging (keyboard, switch access,
    VoiceOver).
  - **Done**, or tapping outside the widgets, stops arranging and keeps
    the new arrangement.
  - With **Reduce Motion** on, widgets do not jiggle: they show an
    outline and their controls instead.
  - Nothing moves outside arranging, and a tap on a widget while
    arranging never opens it.
- A widget refreshes when its dashboard is opened, pulled down or
  changed, and on the member's own writes, never on a timer of less than
  five minutes.

### 7. Trends over time: burn-up and burn-down

Two engine additions, in the style of ADR 0045's E-series:

- **D1, grouping by period.** `GROUP BY` gains `DAY(field)`,
  `WEEK(field)`, `MONTH(field)` and `YEAR(field)` for date and date-time
  fields, read in the workspace's time zone, so a Bar or Line widget can
  show "jobs done each week". Within the query limits of ADR 0019 (3
  group keys, 2,000 groups).
- **D2, burn-up and burn-down from two dates.** A trend widget names a
  start field and an end field of one object (a job's Created at and
  Completed at; a request's Created at and Converted at), a period and a
  range. Burn-up draws the running totals of records started and records
  ended; burn-down draws the records open at the end of each period
  (started on or before it, not yet ended). Both are computed from the
  two fields at the time the widget is drawn, with no history or
  snapshots needed. An optional target line (a number, or zero by a
  date) is drawn for burn-down.

Trends that need a value as it was in the past (open pipeline value on
each day, a status on each day) need history or daily snapshots. They
wait for the analytics store (#183); ADR 0017's history stays per record.

### 8. On the device

- **Local workspaces** serve dashboards, widgets and saved reports, with
  the same engine as the server, so "the phone first" is the same code,
  not a second implementation. Their arrangements and personal widgets
  are kept in the workspace's file and its backups.
- **Synced devices** answer widgets from the replica (as cards are
  today), and say so when the replica may not hold every record a
  widget counts ("On this device"). Their dashboards and arrangements
  sync like other workspace metadata. They follow the server slices.

### 9. What a widget never does

- It never grants access, writes a record, or runs anything but a read
  query as the viewer.
- It never sends a record outside Limiara: no external data source, no
  embedding of other sites, no iframes.
- It never stores a viewer's rows for someone else, and a shared widget
  shows each viewer only their own answer.
- A licence may turn a widget type on or off (ADR 0006), never decide
  what a member sees.

### 10. Slices

1. **Widgets on Today, on the phone.** The builder with Count, List and
   Next; personal widgets on each app's Today in local workspaces;
   arrangements (reorder, resize, hide, reset) kept in the workspace; the
   interface says "widget".
2. **Charts and reports on the phone.** Saved reports served by local
   workspaces; Bar, Line, Pie, Metric and Table widgets; a saved report
   as a widget.
3. **Dashboards.** Personal dashboards beyond Today; the dashboard list
   and picker.
4. **Trends.** D1 and D2, with the Burn-up and Burn-down widgets.
5. **Shared workspaces.** The server's routes for personal widgets,
   dashboards and arrangements; shared dashboards and workspace widgets
   with `reports.manage`; synced devices.

## Alternatives considered

- **A dashboard library or a hosted BI tool.** It would load third-party
  script into the authenticated origin and send records outside Limiara,
  against ADR 0005 and the open core's boundaries. The catalogue stays
  host components over the engine's answers.
- **Widgets as raw query text only.** Simple to build, but most members
  would never write one. The builder writes the text, so nothing is lost
  for those who can.
- **A second query model for widgets.** Rejected as in ADR 0027 §1:
  every widget is a query in the query language, checked the same way.
- **Burn-down from history or snapshots now.** History is per record and
  snapshots need the analytics store; two date fields answer the common
  cases today.
- **Keeping arrangements in the browser.** That is what Today does now,
  and it is lost on another device or a phone reinstall.

## Consequences

- The query language gains period grouping (D1) and the engine a trend
  query (D2), on both stores.
- Local workspaces start serving saved reports.
- New per-workspace storage for personal widgets, dashboards and
  arrangements, tenant-scoped with forced RLS on the server, in both
  stores, in the replica's metadata and in backups.
- The web app gains a general filter builder, reused by saved list views
  later.
- ADR 0041 §5 is amended: Today is a dashboard, its cards are built-in
  widgets, and personal order and hiding move from the browser to the
  workspace.

## Open questions

Names in this ADR that were not agreed in discussion:

- **Dashboard**, and **Edit widgets**, **Add widget**, **Reset**,
  **Move up**, **Move down** and **Done** in the interface.
- The sizes **small**, **wide** and **large**.
- The widget names **Count**, **List**, **Next**, **Metric**, **Table**,
  **Burn-up** and **Burn-down** (Count, List and Next are today's card
  presentations).
- `DAY()`, `WEEK()`, `MONTH()` and `YEAR()` in `GROUP BY`; which day a
  week starts on (Monday, as in Portugal, or the workspace's locale).
- Whether sharing a dashboard needs `reports.manage` or a permission of
  its own (`dashboards.manage`).
- Whether members may also share a dashboard with chosen people rather
  than the whole workspace (ADR 0016's sharing), or only with everyone.
- The limits in §5.
