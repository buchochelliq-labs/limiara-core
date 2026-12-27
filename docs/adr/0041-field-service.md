# 0041: Field service

## Status

Built in part (proposed 2026-12-07): `plugins/field-service` and the "as built"
notes below (#358, #360, #364, #367, #379) say what is in. Builds on ADR 0005 (UI composition and extension
security), ADR 0011 (the shell, Home and the `dashboard-card` slot),
ADR 0015 (metadata-driven objects), ADR 0019 (the query language),
ADR 0024 (Limiara on the device, §6 local-only capabilities), ADR 0030
(content-free notifications), ADR 0032 (quick actions), ADR 0033 §2
(plugin-declared objects), ADR 0034 (the assistant bridge), ADR 0035
(Contacts on the object engine), ADR 0037 (the sales pipeline), ADR 0038
(personal data protection), ADR 0039 (object areas) and ADR 0040 (plugin
capability grants). This is a design; delivery slices are in §19.

Decided by the product owner (2026-12-07):

- **Field service comes first.** It is the first full application on the
  engine, because there is a real customer for it. The Sales pipeline
  (ADR 0037) continues, but field service work takes priority when the two
  compete.
- **Maps on the phone** are native: MapKit on iOS, through a native plugin
  with a declared local capability, asking for an OS permission only when
  one is used. **Directions** are handed to the member's chosen maps app
  (Apple Maps, Google Maps or Waze) through each app's documented links,
  with the address, and the coordinates when known. No map SDK is needed
  for directions.
- **Maps on the web** use a tile and map provider that the workspace
  administrator configures. The map renderer is first-party code, bundled
  and pinned at build time; only tiles and style data come from the
  provider. With no provider configured there is no map view, and lists
  and the calendar still work (§12).
- **A customer-facing portal** (clients approving quotes, paying, booking)
  is out of scope for this ADR and for the open core.
- **Texts to customers** use no SMS provider. "On my way" opens the
  phone's own Messages app with a prefilled message to the client's
  number, which the member sends. A provider-backed messaging connector is
  deferred.
- **Apps** (added the same day): a member switches between apps, each
  with its own navigation and home, and has a default. Sales and Jobs
  come first (amended below). Apps are presentational and grant nothing.
  Customers use an app as shipped, customise it through a workspace layer
  that survives upgrades, or build their own (§6).
- **The first version is for one person, offline** (added the same day):
  a sole trader running a standalone workspace on their phone (ADR 0024),
  with no server. Slices are delivered in the order of §19's "First
  version" list. Features that need a server or several members (the web
  map's proxy, the dispatch board) follow later.
- **No customer self-booking** in this version. Booking by customers
  belongs with the customer-facing portal (§15), later.
- **The arrival prompt** (added the same day): when the member arrives at
  a visit's address, the phone asks whether they are starting that job,
  and the member accepts or declines. Arriving is never taken to mean
  starting: nothing changes unless the member accepts (§13).
- **Today and My day are one page on the phone** (2026-12-08): the
  Jobs app's home is named Today and holds the next visit, today's
  visits in order and the app's cards (§8).
- **Portugal first, in Portuguese** (2026-12-08): the first customer is in
  Portugal, so European Portuguese ships with English. An agent translates
  first and a second agent reviews; anything can be relabelled, while the
  names underneath stay the same and in English (§20, ADR 0042).
- **Two apps, Sales and Jobs, in the first version** (2026-12-08): the
  sole trader does the office work and the visits, so the separate
  Service and Visits apps first proposed become one **Jobs** app. Sales
  and Jobs are needed from the start, so apps part one moves into the
  first version, ahead of Today and the Field Service plugin, which
  declares Jobs as it lands. Until Today is built, an app's home lists
  its items (Today on the web was built on 2026-12-09, §5). The app builder and workspace layer (part
  two) stay later, and a business that wants separate office and
  technician apps builds them there (§6, §19).

Security review (2026-12-07), folded into this proposal:

- Address storage follows ADR 0038: history masks the parts, and the
  change log, events and the outbox carry ids only (§2).
- A masked address is masked whole, and links, pins and texts are built
  only from values the member can read (§2, §3, §9, §10, §11).
- Cards and calendar colours that depend on an unreadable field are not
  shown (§4, §5); the launcher shows nothing from an app the member
  cannot use (§6).
- The map proxy reaches only operator-listed hosts, rewrites style URLs,
  keeps the key out of responses and logs, and sends inert responses;
  the renderer loads no script from elsewhere; direct mode is audited and
  shown to members (§12).
- Link parts are cleaned before encoding (§3, §9); device pins never
  override the lease, wipe or loss of access (§8); the Live Activity is
  minimal by default and App Intents need an unlocked device (§17).
- Server geocoding is a purpose and a processor under ADR 0038, with a
  workspace opt-in (open questions).

## Context

Field service businesses (trades, cleaning, maintenance, installers) take
requests from clients, turn them into jobs, schedule visits, send people
to the client's address, and record what was done. Comparable products
put three things at the centre: a schedule (a calendar and a dispatch
board), a technician's day on the phone (where to go next, how to get
there, what to do), and a short path from a request to a paid invoice.

The platform already carries most of this:

- plugins declare engine objects in their manifests (ADR 0033 §2), with
  tenancy, sharing, permissions, field-level security, validation,
  automations, quick actions, audit, events, history, search, reports
  and the device replica, without code of their own;
- the path, the board and conversions (ADR 0037 §2 to §4) serve a job's
  status and turning a request into a job;
- the device replica works offline and queues changes (ADR 0024);
- quick actions (ADR 0032) give one-tap status changes;
- the assistant bridge (ADR 0034) lets a system assistant read and,
  with confirmation, write.

The pieces missing are mostly domain-neutral, and Sales needs them too:

1. **An address field.** Addresses are text fields today, so nothing can
   open them in a maps app, put them on a map or sort by locality.
2. **A calendar view.** Object homes are a table or a board. Nothing
   shows records on a day, a week or a month.
3. **A Home built from cards.** ADR 0011 names the `dashboard-card`
   slot, but no plugin can contribute a card, so Home lists features.
4. **Apps.** Navigation is one list of every enabled feature. An office
   worker and a technician need different views of the same workspace.
5. **Maps.** There is no map, and the platform's rule against
   third-party script in the authenticated origin (ADR 0005) rules out a
   provider's hosted map script.

CLAUDE.md keeps business capabilities out of the kernel. The field service
objects are therefore a first-party, manifest-only plugin, like Sales, and
the pieces above are platform features any object can use.

## Decision

### 1. Priority

Field service is the first application to be delivered end to end on the
engine. Where its slices and the Sales slices of ADR 0037 compete, field
service goes first. Sales slices already under way are finished. Several
pieces here (the address field, the calendar, Today cards and apps) serve
Sales as much as field service.

### 2. The address field

The engine gains an `address` field type with structured parts:

| Part | Type | Notes |
| --- | --- | --- |
| `line1` | text, up to 255 | |
| `line2` | text, up to 255 | |
| `locality` | text, up to 120 | town or city |
| `region` | text, up to 120 | state, county or province |
| `postcode` | text, up to 20 | kept as entered, no format check |
| `country` | ISO 3166-1 alpha-2 code | optional; a workspace default may fill it |
| `latitude` | decimal degrees, -90 to 90 | optional; set only with `longitude` |
| `longitude` | decimal degrees, -180 to 180 | optional; set only with `latitude` |

- **One field.** An address is one field with one set of read and write
  permissions (ADR 0035 G5) and one classification (ADR 0038). A client's
  address is personal data, and the Contacts addresses are classified so.
- **Masking.** An address the member cannot read is masked whole
  (`••••`), coordinates included; no part is kept. This adds the address
  to ADR 0038 §3's masks by field type. In queries, filters, sorts and
  reports a masked address behaves as a field the member does not have.
- **Queries.** The query language (ADR 0019), reports, list filters and
  sorting reach the parts as `field.locality`, `field.postcode` and so
  on. Global search indexes the text parts, not the coordinates.
- **Formulas.** Formulas read the parts the same way, and
  `ADDRESSTEXT(field)` gives the address as one line.
- **Storage.** Both stores keep each part typed, so the parts can be
  filtered and sorted, with a tenant-first index on the postcode only
  when the object asks for it. The device replica carries the parts,
  masked under ADR 0038 §9 as any value is. History (ADR 0017) carries
  the parts, masked under ADR 0038 §3. The change log, events and the
  outbox name the field and carry ids only, never address parts or
  coordinates.
- **Validation.** A required address needs `line1` or coordinates.
  Coordinates out of range, or one without the other, are refused with
  `validation.address_coordinates`.
- **Forms.** The form shows the parts as labelled fields in the order
  the country uses, falling back to the order above. On the phone they
  stack in one column.
- **Geocoding is deferred.** The engine never turns an address into
  coordinates. Coordinates come from the member, an import or an
  integration. Geocoding through a provider, or on the device, is a later
  decision (open questions), because either sends the address to a third
  party.
- **Contacts.** People and organisations gain address fields when they
  move to the engine (ADR 0035); until then, field service addresses
  live on its own objects (§7).

### 3. Open in Maps and directions

Every address field offers **Open in Maps** and **Directions** on the
record page, in lists and on cards, wherever the field is readable.
They are built only from values the member can read, never from a masked
value: a member who may reveal the address reveals it first (ADR 0038 §4),
and the action is offered after that.

- **Hand-off, not a map.** Both open the member's chosen maps app through
  its documented link: Apple Maps (`maps.apple.com`), Google Maps (its
  `api=1` map URLs) or Waze (`waze.com/ul`). The link carries the
  address text, and the coordinates when known. Directions start from the
  member's current position, which the maps app, not Limiara, works out.
- **The shell builds the link.** Links are built by the shell from the
  field's parts. Control characters and bidirectional formatting
  characters are removed from each part, then each part is encoded.
  Metadata never carries a URL (ADR 0005), and a plugin cannot change
  where the link goes. Web links open with `rel="noopener noreferrer"`.
- **The member chooses.** The choice is a personal setting, kept per
  device, since the installed apps differ. On iOS, the app offers only
  installed maps apps among the three, through the URL schemes it
  declares it may query; Apple Maps is the default. On the web the same
  three are offered, opening in a new tab, Google Maps by default.
- **What leaves.** Opening a link sends the address to the chosen maps
  provider, as the member's own act. Nothing is sent before the member
  taps.
- **Opening the link on the phone** uses the shell's link opener, which
  opens only the links the shell builds: the three maps providers,
  `tel:` and `sms:` (§9). It is not a capability a plugin holds.

Note (2026-12-25): **directions on the iPhone, as built** (decided by the
product owner; not yet tried on an iPhone). Navigate, Directions and Start
navigation (§10) open turn-by-turn directions by car in the member's app.
The page passes the shell the coordinates, or else the address on one line
of at most 200 characters, and an app's name, never a link: the shell
builds and checks one of three links, `maps.apple.com/?daddr=`,
`google.com/maps/dir/?api=1` and `waze.com/ul`, with nothing else in it
(`/api/device/navigation`). The app is asked for the first time only,
among those installed (`LSApplicationQueriesSchemes` names Google Maps and
Waze; Apple Maps comes with iOS), kept on the phone and changed in
Settings → Navigation app. It is asked again when the kept app is gone,
and never when there is only one. Open in Maps, and every link in a
browser or on Android and desktop, stay as they were.

### 4. The calendar view

An object home can show its records as a **calendar**, for any object with
a `date` or `date_time` field.

- **Declared fields.** The manifest names `calendar_start` and an
  optional `calendar_end`; administrators may set them for custom objects
  in the Object Manager. *Delivered for plugin objects:* `calendar_start`
  names a `date` or `date_time` field, and `calendar_end` another field of
  the start's type, which needs the start; both are object metadata, in
  the describe API and on devices. A member who cannot read the start sees
  neither, and one who cannot read the end sees the start alone. Visits
  declare theirs. The calendar draws an entry from its start to its end
  and moves the end with the start, keeping the length; setting them in
  the Object Manager is in the roadmap. A `date` start shows an all-day entry. Without an
  end, a `date_time` entry lasts an hour on the grid.
- **Views.** Day, week and month on wide screens. On the phone the
  calendar opens as an agenda list (one row per entry, grouped by day),
  with a day view one tap away. The choice is remembered per object on
  the device, as the board's is (ADR 0037 §3).
- **Reading.** Entries come from the same list query as the table, over
  the visible range, with the member's list filters. A range loads at most
  500 entries; a range with more says so and asks for a narrower filter.
  An optional colour-by picklist field colours entries by option; for a
  member who cannot read that field, entries are not coloured and no
  legend is shown.
- **Rescheduling.** Dragging an entry to another time moves the start, and
  the end by the same amount, through the normal update with the record's
  version. A member who cannot edit both fields (permissions or
  field-level security) sees no drag handle. On a conflict the entry
  returns and a message says why. Keyboard and phone users get a
  "Reschedule…" action with date and time fields; every move is
  announced.
- **Time zones.** Workspaces have no time zone yet (ADR 0019). The
  calendar shows `date_time` values in the member's device time zone and
  says which one. A workspace time zone is an open question.
- **Offline.** The calendar reads and writes the replica like every list.

### 5. Today: Home from cards

Home becomes **Today**, built from cards in the `dashboard-card` slot of
ADR 0011.

- **Cards are declared, not coded.** A manifest declares
  `[[dashboard_cards]]`: a name, a label, a query in the query language
  over the plugin's objects or its dependencies', a presentation and a
  target. Presentations are host components:
  - `list` (up to ten records, with their name and up to three fields);
  - `count` (a number, with an optional comparison period);
  - `next` (one record, with its address actions and up to three quick
    actions, for "what to do now");
  - `report` (a saved report's chart, ADR 0027).
- **Parameters.** Card queries may use `$me` (the signed-in member) and
  date literals such as `TODAY()`. Nothing else is supplied to them.
- **Access.** A card runs its query as the member, under sharing and
  field-level security. A card whose objects the member cannot read is
  not shown. A card whose query, or comparison period, filters, sorts,
  groups or colours on a field the member cannot read is not shown
  either: the condition is never dropped to make the card work, since
  filtering on a value is a way of reading it (ADR 0038 §3). A card never
  shows a count of records the member cannot open.
- **Order.** The app (§6) gives the cards and their order; a member may
  reorder and hide cards (ADR 0011's personal layer), never add one they
  cannot read.
- **Workspace cards.** Administrators may add cards from saved reports.
- **Offline.** On the device the cards are answered by the replica.
- **Phone.** Cards stack in one column at 390 points wide; a `next` card
  comes first and its actions are full-width buttons.
- **Part one, as built** (2026-12-09, #358). A `count` card's query is
  `SELECT COUNT() … FROM …` without `GROUP BY`, run as any query, so it
  counts only what the member can open. A `list` or `next` card's
  `fields` must be selected by its query as written and be fields of its
  `FROM` object itself. A card is offered only when its query, or its
  report's, plans for the member (field-level security included); one
  answered that the member cannot use is indistinguishable from one that
  does not exist. Cards are answered by
  `GET /api/v1/workspaces/{id}/dashboard-cards/{card id}`, on the server
  and over the replica. The comparison period, quick actions on `next`,
  personal order and workspace cards follow
  ([objects](../plugins/objects.md#dashboard-cards), roadmap).
- **Part two, as built** (2026-12-09, #358). On the web, an app's home is
  its Today: the greeting, then the app's cards with `next` cards first
  and the rest in the app's order, then the app's items. Each card loads
  on its own; one that answers 404 is left out, another failure shows on
  that card with Try again, and an empty answer says so. The shell draws
  the four presentations with its own components and renders everything
  from plugins and records as text. Field values follow the record pages
  (the object's describe for picklist labels and dates, the users
  directory for member names), and fall back to the value's shape when
  either cannot be read. On the web, Directions and Open in Maps on the
  `next` card hand off to Apple Maps, as the address field's Open in Maps
  does, until the member's choice of maps app (§3) is built. Cards stack
  in one column on narrow screens, where the `next` card's actions are
  full-width buttons.
- **Part three (a), as built** (2026-12-09, #358). *Comparison periods.*
  A `count` card may declare `compare = { query = "…", label = "…" }`: a
  second `SELECT COUNT() … FROM …` over the card's own `FROM` object,
  without `GROUP BY`, under the same parameters (`$me` and date literals
  only), and a declared label of 1 to 40 characters ("yesterday", "last
  week"), never computed. Only `count` cards compare; the manifest refuses
  anything else (`ManifestError::InvalidDashboardCard`). We chose a whole
  second query over a period applied to the card's own query (say,
  `compare = "YESTERDAY"` rewriting `TODAY`) because it states exactly
  what is counted, needs no rewriting of a query by the engine, and fits
  periods that are not one literal shifted (this week so far against all
  of last week). The card is offered only when both queries plan for the
  member, so a comparison that filters on a field the member cannot read
  hides the whole card, and both are answered through the normal query
  path, so the comparison counts only records the member can open. The
  answer adds `"compare": {"label": …, "count": …}`; a comparison that
  fails when answered makes the card `404 resource.unavailable`, like its
  own query. Jobs' Done today compares with yesterday and Sales' New
  leads this week with last week. On the web the comparison sits under
  the number ("2 yesterday") with an arrow and a signed change, and is
  said as one sentence ("3 more than yesterday (2)"), so neither colour
  nor the arrow alone carries it.
  *Personal order and hiding.* On the web, **Customise** on Today lets the
  member move each card up or down (buttons, keyboard accessible; focus
  stays on the moved card) and show or hide it, with **Reset to the app's
  order**. The arrangement is the member's own (ADR 0011's personal
  layer): kept in this browser's storage per workspace, member and app,
  read back as untrusted data (an object of two lists of at most 32 ids
  each), and any failure or malformed value means no preference. It never
  adds a card: ids of cards no longer offered are ignored, and a card the
  app newly offers appears at the end, shown. A `next` card stays pinned
  first, as on the phone (above), and cannot be moved, but may be hidden.
  Syncing the arrangement across devices, workspace cards from reports
  (part three (b)) and quick actions on `next` follow (roadmap).
- **Part three (b), as built: workspace cards** (2026-12-09, #358). Members who manage
  reports (`reports.manage`, the permission that already shares a report
  with the whole workspace) add saved reports to an app's Today, after the
  plugin's cards, at most ten per app. The placement is kept per workspace
  in `app_report_cards` (forced row-level security, tenant first), and
  every addition and removal is audited and leaves an event naming the app
  and the report only. A placement grants nothing: only a report shared
  with the workspace can be added, the card shows only while it still is,
  and each member is offered it only when the report's query plans for
  them, with its rows run as them. Such a card's id is
  `@report:<report id>`, which no plugin's card id can be. Devices neither
  show nor change them, as they serve no reports
  ([objects API](../api/objects.md#workspace-cards)). On the web,
  **Customise** gains **Reports for everyone** for members holding
  `reports.manage` (never in the device app): it offers the reports they
  see that are shared with the workspace and not yet on the app, adds one
  with **Add for everyone**, and takes one off from its row, marked **For
  everyone**; the shell then reads the UI contributions again, as the
  revision covers the app's cards. Each member still orders and hides
  them like any other card.

### 6. Apps

An **app** is a named, ordered set of navigation items with its own Today
home. It is presentational only.

- **It grants nothing.** An app never grants access. Items whose objects
  the member cannot read are hidden, and a card's access is its own
  (§5). ADR 0039 says areas are not navigation; apps are that separate
  presentational layer, and never decide access.
- **Declared by plugins.** A manifest may declare `[[apps]]`: a name, a
  label, an icon, ordered items (the plugin's objects, its dependencies'
  objects, saved reports, and views such as an object's calendar or map)
  and the home's cards. Sales declares **Sales** (leads, opportunities,
  pipeline and reports). Field Service declares **Jobs** (Today, which
  is My day, then requests, jobs, visits, the schedule, clients and the
  map; invoices later).
- **Three ways to use apps,** as objects and fields are customised
  elsewhere:
  - **As shipped.** A plugin's apps are fixed and change only when the
    plugin is upgraded.
  - **Customised.** A workspace customises a plugin app through a
    workspace layer over it: rename it, reorder or hide items, add
    workspace objects, pages and reports, and choose its home cards. The
    layer survives plugin upgrades: items the upgrade adds appear at the
    end, and items it removes leave the layer. "Reset to shipped" removes
    the layer. A workspace may instead copy a plugin app into a workspace
    app, which no longer follows upgrades.
  - **Bespoke.** Administrators build workspace apps from scratch in
    Settings, in an app builder: a name, an icon, items from any object,
    page or report the platform exposes, and home cards.
- **App policies, an extension point.** What a workspace with a team
  needs around apps is supplied through a domain-neutral extension point,
  `app_policy`: role defaults, which roles list an app in their launcher,
  app templates shared across workspaces, moving apps between
  environments and a history of app layouts. A policy can only narrow
  what a launcher lists or choose a default among apps the member can
  already use; it never adds an item, a record or a permission. Without
  a policy every member is offered every app they can use, and the
  default comes from the device and the member (below).
- **Customising never grants access.** Administrators with
  `ui.metadata.manage` customise and build apps. Adding an item to an app
  shows it only to members who can already read it; an app policy's
  roles decide whose launcher lists the app, nothing more.
- **Metadata.** Apps and their layers are workspace metadata: versioned,
  audited and published as events (`platform.ui.app-created.v1`,
  `-updated.v1`, `-deleted.v1`, carrying ids and versions only), moving
  the metadata version so devices refetch.
- **Switching.** The launcher (its "Apps" heading) lists the apps the
  member can use: those with at least one readable item. It shows no
  app, item or count from an app the member cannot use. A saved report
  in an app follows the report's own sharing (ADR 0027). The rail shows
  the current app's items. The top bar shows the current app's name. On
  the phone the switcher is at the top of the navigation drawer.
- **Default.** A member may choose their own default, kept on the server as a member preference so
  it follows them across devices, and may override it on one device (for
  example Jobs on the phone, Sales on the desktop). The app shown on
  start is the first of: the device choice, the member's default, an
  app policy's role default when one is in place, the first app
  available. A default the member cannot use is skipped.
- **Deep links.** A link to a record works whatever the current app. When
  the current app does not include the record's object, the shell
  switches to the first app that does, for this visit only, and the
  default is unchanged. When no app includes it, the record opens with
  the current app's navigation.
- **Contributions.** The UI contribution endpoint carries the apps, their
  items and cards, already filtered for the member, so the shell never
  names a business plugin. The device bridge's contributions carry them
  too.
- **Without apps.** A workspace whose plugins declare no app gets one
  "All features" app listing every enabled feature, as today.

Decided by the product owner (2026-12-25): with Field Service on, Limiara
opens in Jobs rather than Sales; customers are in the Jobs menu; and each
member can choose which app opens. As built:

- **The first app.** An app may declare `order`, 1 to 1000. The host sends
  the apps lowest first, those without an order after them, then by plugin
  id, then as their plugin declares them, so a server and a phone agree.
  The shell opens the first when the member has chosen none, and names no
  plugin. Jobs declares 10 and Sales none: a workspace without Field Service
  is unchanged. An order arranges; it grants nothing.
- **The choice in Settings.** **Settings → Open the app in** lists the apps
  the member can use and marks the default. It is hidden when there is only
  one, as with only Field Service and Contacts on: Jobs then covers every
  entry, so there is no **All features** either, and a stored choice of it is
  skipped. The member's default is still kept in browser storage and not on the
  server as **Default** above intends, so it and the device choice reach
  equally far. Settings therefore shows one choice, and making it replaces
  both. The app menu keeps its two. Switching apps is for the visit and
  changes neither.
- **Customers in Jobs.** Jobs lists Contacts' people and organisations after
  its own items, as optional dependency items: absent while Contacts is off,
  not yet on the engine or not readable by the member. They come last so the
  phone's bar keeps Today, Requests, Jobs and Visits. The visits calendar,
  which was the fifth tab, joins customers in **More** while they are listed.
  A server workspace whose navigation keeps the Contacts pages (ADR 0035 §3)
  has its apps' items for people and organisations opened there too.
- **An app needs something of its own.** An app that lists its plugin's own
  objects or reports is offered only to a member who can read one of them.
  Otherwise reading people alone would offer Jobs, and open it first.

### 7. The Field Service plugin

`plugins/field-service` (`platform.fieldservice`) is manifest-only, like
Sales. (The id has no underscore or hyphen: a plugin id may hold
hyphens and an object namespace underscores, so only letters and digits
satisfy both; amended 2026-12-08, when the plugin was built.) It depends on Contacts, and on Activities as an optional
dependency. Its lookups to people and organisations are engine lookups
to `platform.contacts:person` and `platform.contacts:organisation`, so
they wait for ADR 0035's migration as Sales' do; it never reads Contacts'
tables.

**Request** (`key_prefix = "req"`, public read sharing, history tracked):
what a client asks for.

- title (the record name), client (lookup to Person), organisation
  (lookup to Organisation), description, address, preferred date (a date) and preferred time (morning, afternoon, any time; first declared as one "preferred dates" text field),
  source (phone, email, web form, referral, other);
- status, the path field: new, assessing; converted (positive), declined
  (negative);
- `converted_at` and `converted_job` (lookup).

It declares a conversion (ADR 0037 §4) into a Job, mapping the client,
organisation, address and description.

**Job** (`key_prefix = "job"`, public read sharing, history tracked): the
work agreed with a client.

- title (the record name), client, organisation, site address (address),
  description, instructions for the visit;
- status, the path field: unscheduled, scheduled, in progress; done
  (positive), cancelled (negative);
- quote (lookup, once quotes exist, §14).

**Visit** (`key_prefix = "vis"`, private sharing, history tracked): one
trip to the client.

- job (lookup to Job, required);
- scheduled start and scheduled end (`date_time`, start required and
  indexed), the calendar fields;
- the **owner is the assigned member**: reassigning a visit is an owner
  change, recorded and audited, which moves the visit to the new member's
  replica;
- address, this visit's own when it has one; a visit without one is at its
  job's site address, read when it is shown (§8, "Who a job is for, and
  where a visit is");
- status, the path field: scheduled, on the way, in progress; done
  (positive), cancelled (negative);
- `started_at`, `finished_at` (`date_time`), completion notes, and
  `set_off_at`, when the member was last on their way (added 2026-12-25,
  [ADR 0054](0054-notifications-the-phone-writes.md#when-the-member-set-off));
- signature and photos once the file field (#198) exists: photos as a
  file field, the signature as an image drawn on the device with a
  first-party component, with the signer's name.

**Checklist item** (`key_prefix = "chk"`, sharing controlled by its
visit): a step to do on a visit.

- visit (master-detail to Visit), label, position, done (boolean), note.

The plugin also ships:

- **Quick actions** on Visit (ADR 0032): On my way (status), Start
  (status and `started_at`) and Done (status, `finished_at` and
  completion notes), each offered only from the statuses before it.
- **Validation:** a visit's end is after its start; Done needs every
  required checklist item done.
- **Rollups** on Job: visits scheduled, visits done, and the next visit's
  start; a starting automation sets the job to scheduled when its first
  visit is created.
- **Reports:** visits by status this week, jobs done this month, requests
  by source, and unscheduled jobs.
- **Today cards** for the Jobs app (§5, §6): the next visit, the rest of
  today, requests to assess and unscheduled jobs; with several members,
  today's visits by member.
- **Areas and role templates** (ADR 0039): `platform.fieldservice:all`,
  an Office template (read and edit on every field service object, and
  `view_all` and `modify_all` on visits and checklist items, because
  visits are private to their owner: without `modify_all` the office could
  see a technician's visit but not reschedule or reassign it, ADR 0016)
  and a Technician template (read requests and jobs, read
  and edit their own visits and checklist items). A template grants
  nothing until a workspace adopts it.

### 8. My day on the phone

**My day** is the Jobs app's Today home: the member's visits today,
in order of start, with a `next` card on top.

- **One page, called Today.** On the phone, Today and My day are the
  same page, named Today in the menu, the title bar and the shell's
  strings: the `next` card, today's visits in order, then the app's other
  cards (§5), such as progress. There is no separate My day item. Linking
  to My day opens Today in the Jobs app.

- **The next visit card** shows the client, the time, the address and the
  job's instructions, with **Navigate** (§3) and, when there is a number
  the member may read, **Call** beside it, and
  **On my way** (§9) and **Start** side by side under them. Once started,
  the card shows the checklist and **Done**. (Amended with My day part A:
  the three actions were first drawn full width, one under another; side
  by side keeps the card within one phone screen.)
- **Who a job is for, and where a visit is** (Field Service 0.1.18). New
  job links the customer picked from Contacts and leaves the job's typed
  client fields empty, and its first visit has a name and times only. The
  card, the message of §9 and the map now read both when they are shown,
  as the member, and copy nothing:
  - *The client and the number* are the job's customer's, a person or an
    organisation, before what is typed on the job. So a number corrected in
    Contacts is the one used, and no second copy of a client's details is
    kept, exported or left behind when Contacts erases a person. The typed
    ones serve jobs without a customer and those whose customer has no
    number the member may read.
  - *A name goes with its number.* Whoever has the number is the one
    greeted and the one Call names. When the customer has no number and
    the job's typed contact has one, the message says "Hi, …" to them, not
    "Hi João"; Call reads "Call Maria Silva" to a screen reader always,
    and in print too when she is not the client the card shows. With no
    name the member may read, Call shows the number.
  - *One rule for Call* on the Next visit card and at the top of a
    visit's, a job's and a request's page: `[[record_calls]]` in the
    manifest names each object's numbers, and whose each is, once, and
    `GET .../records/{id}/call` answers it as the member. For an object no
    plugin declares it for, the page does what it did before: the record's
    own first phone, or else that of the first of up to three records it
    points to that has one, and it looks no further than those. The phone
    icon on a row of a list still dials that row's own phone field, and
    its menu names the field: a list does not ask about each of its
    records.
  - *The address* is the visit's own or, while that is empty, the job's
    site address. Copying it when the visit is made was the first plan; a
    copy would not reach the visits that already exist, would go stale when
    the job's address is corrected, and would put the address where a
    member from whom the job's is hidden could read it. What reading it
    costs: a visit is not found by searching for its job's address (the job
    is), and correcting a job's address also changes where its past visits
    show. A visit that must keep its address has its own typed.
  - *What the member may not read stays unread.* A visit whose own address
    is hidden from them shows none, since showing the job's would say that
    the visit has none, or would be the wrong place; that holds whatever
    other address fields the workspace added to the visit. A job's client
    name hidden from them is not shown on a card from the customer either,
    since the card shows that field. The message, and Call, use the
    customer's own name, which the member may read in Contacts: hiding the
    typed name on the job does not hide the customer's. A customer the
    member may not open, for sharing or permission, gives neither name nor
    number.
  - In the engine these are paths, for any plugin: a field, or one through
    at most two references, a related-to field among them, followed only to
    the objects its allowlist names. A card declares `prefer` and
    `address_fallback`, an object's `record_calls` its `numbers`, and a
    message `to` and `names`; none names Contacts in the platform
    ([Plugin objects](../plugins/objects.md#dashboard-cards)). One answer
    reads each object and record once, as its one member, and keeps
    nothing for the next.
  - ADR 0045's model replaces the interim customer and gives a visit its
    own copy of its property's address (its §6); this rule serves until
    then, and still serves a visit without one.
- **Done is final.** Done asks for a second press on the card and the
  record page (the manifest's `confirm`), even for a member who may not
  write the completion notes, and a done visit is not reopened: the
  plugin's `done_stays_done` rule refuses any status change from done,
  however it is saved (an edit, the path, a device's push, the assistant).
  The record page's path keeps its steps and shows the refusal, then
  reloads the record, rather than hiding steps on a closed record: other
  objects' paths reopen closed records on purpose (ADR 0037). More work
  after Done is a new visit. (Amended with My day part A, Field Service
  0.1.9.)
- **Always on the device.** An object may declare a **device pin**: a
  query whose matching records the replica always keeps local, never
  moved to cold storage (ADR 0024, "Tiered storage"). Visit pins
  `owner = $me AND scheduled_start >= YESTERDAY() AND scheduled_start <
  TODAY() + 8`, with their jobs and checklist items. So My day, the
  addresses and the checklists work with no network.
- **Pins keep nothing the member may not have.** A pin decides only where
  a record is kept on the device, never whether it is there: the offline
  lease still locks the replica, a wipe still deletes it, and a record
  the member loses access to still leaves. A pin's query has a record cap
  (500 by default), checked when the plugin is installed; a manifest whose
  pin cannot be bounded is refused.
- **Offline changes.** Status changes, checklist ticks and notes queue
  offline as ordinary record changes. Each status change reaches the
  server as its own update, in the order made, so the visit's history and
  after-save automations see On my way, In progress and Done; other edits
  go with the step they were made in or after. The times set by Start and
  Done are the device's, marked as asserted by the device (ADR 0024,
  "Trusted elapsed time").
- **Conflicts.** If the office cancelled or reassigned a visit while the
  member was offline, the push meets a conflict. The member sees the
  office's change and their own, field by field, as for any record; a
  visit no longer theirs leaves the replica once the change arrives, and
  their unsent notes are kept as a draft (ADR 0036) to send to the office.
- **Notifications** stay content-free (ADR 0030). A new or moved visit
  wakes the device to sync; the member sees it on Today, never in a push
  text.
- **Part C, as built** (2026-12-22, #360). *Device pins.* An object
  declares `[objects.device_pin]` with a `filter`, a `cap`, `lookups` and
  `children` ([objects](../plugins/objects.md)). Installing refuses a cap
  outside 1 to 2,000 (`plugin.device_pin_cap_invalid`), a filter that
  does not bound an indexed date or date-and-time field from below and
  above with top-level `AND` conditions (`plugin.device_pin_unbounded`),
  and one that follows a lookup, uses a subquery or names another
  object's fields (`plugin.device_pin_invalid`). Visit pins
  `owner = $me AND scheduled_start >= YESTERDAY AND scheduled_start <=
  NEXT_N_DAYS:7`, which the planner reads as before `TODAY() + 8`, with
  its job and checklist items. `GET /sync/pins` answers the ids the pins
  keep, queried as the member and capped per object; anything the member
  cannot read is never in it. Tiered storage (ADR 0024) is not built, so
  today a pin means *the sync fetches every pinned record the replica
  lacks, in full, and keeps it*: it protects against a pinned record the
  change log would not bring back (shared with the member after the
  device's first sync, which leaves no change in the log for them, or
  dropped from the replica), not yet against eviction to
  cold storage, which does not exist. The lease, wipe and revocations are
  untouched: a reassigned visit is revoked and forgotten despite its pin.
  *Offline changes.* A synced device now takes each object's active
  before-save automations that set only the record's own fields
  (`GET /objects/{object}/before-save-automations`, readable by every
  member who reads the object, as validation rules are) and runs them
  offline, so Start and Done set Started at and Finished at with the
  device's clock rather than the server's at push time. A push marks the
  date-and-time values that a before-save `NOW()` set on the device
  (`device_clock`: the fields, the device's wall clock as it sent and its
  trusted elapsed time when the app gives one). The server accepts the
  marker only from a synced device's push
  (`sync.device_clock_not_accepted` otherwise), keeps the values as sent
  and records `device_clock` in that record's audit entry, with
  `asserted_by: "device"` and its own receive time. Status changes,
  ticks and notes push in the order made. *Conflicts.* A visit the office
  cancelled while the member started it offline waits for the member with
  the status field by field (base, theirs, the office's), and their note
  kept on the device. Still to build: showing these conflicts to the
  member, and keeping the unsent changes of a visit reassigned away as a
  draft (see the roadmap). *Notifications.* Tests check every key and
  value the APNs and FCM requests carry, against an exact set, and every
  header: the device token, the workspace and fixed constants only.
- **Review fixes, as built** (2026-12-22, #360, after #483).
  - *Automations the device runs.* Only before-save automations that are
    safe to run twice reach a device: those whose values read no field
    that any of the object's device automations set. The device runs them
    on the member's save and pushes what they set, and the server runs
    every before-save automation again over the pushed values; one such as
    `count = count + 1` would otherwise count twice, so it stays on the
    server. A condition or `when` may read the fields its own automation
    sets, but not one another device automation sets: automations run in
    order, so one setting `b` from `a` after one setting `c` from `b`
    would leave `b` on the device and `c` on the server. A guarded
    timestamp (`ISBLANK(finished_at)` in the condition, `NOW()` as the
    value) sets nothing the second time and runs on both. A device made
    before this rule takes the definitions again once at its next sync,
    so it drops the automations the server no longer serves it.
    The same timestamp written as a value, `IF(ISBLANK(finished_at), NOW(),
    finished_at)` (or `BLANKVALUE(finished_at, NOW())`), also runs on the
    device (decided 2026-12-22), so an offline Start records when the
    member tapped it: it reads only the field it sets and, once set, keeps
    it, so running it again changes nothing, as long as no other device
    automation sets that field. The server stores the device's time for a
    field that was blank, and labels it as the device's under the same
    conditions as a plain `NOW()` stamp; a field the server already holds
    keeps the server's time, and nothing is labelled. Only that exact
    shape, however spelled or spaced, counts: a different field in the
    guard, or `NOW() + 1`, reads what an automation sets and stays on the
    server. The list also leaves out, for each member, any
    automation whose condition, `when`, values or targets name a field
    hidden from them (field-level security), so its text never reveals
    one; the server still runs it on push.
  - *What the server labels the device's.* `NOW()` is found in the
    compiled formula, however it is spaced. The server stamps a field
    `asserted_by: "device"` only when the marker names it, the operation
    sent a value for it, the change wrote it, the server's own before-save
    automations set it from `NOW()`, and the record kept the value sent:
    a time the server's automations set again is the server's. A marker
    naming a field that is not one of the object's date-and-time fields
    the caller may read, or malformed, is refused with its own code,
    `sync.device_clock_invalid`; `sync.device_clock_not_accepted` stays
    for a marker from anything but a synced device's push. A stamped value
    later than the server's receive time is kept and listed under
    `after_received`, never refused.
  - *Trusted readings per change.* The device records, with each of the
    member's changes, the values it wrote and the trusted elapsed time as
    it was made (`replica_change_values`). A push sends, per stamped field,
    the reading of the change that set it (`changed`), beside the reading
    at send time; the audit entry keeps both and, from the same boot, the
    time between the change and the push on a clock the member cannot set
    (`elapsed_before_send_ms`). The shipped app has no trusted clock yet
    (`with_trusted_clock` is not wired in the device's replica engine,
    since neither iOS nor Android exposes its monotonic clock to it so
    far), so today a push sends no `changed` and only the wall-clock times
    are recorded; the readings start once the app supplies the clock
    (roadmap). Until then a device never sends `changed`, so a server
    that predates it sees the same marker as before.
  - *One update per step.* A record's offline changes merge into one
    update until a change writes again a *step field* that an earlier
    change in the update already wrote; that change starts the next
    update. Step fields are the object's path field (ADR 0037 §2) and the
    fields its update quick actions preset: the fields that move a record
    through its stages. So each status change, and the times its
    automations set, reaches the server as its own update, in the order
    made, each with its own marker, and the history and after-save
    automations see every step. Edits to other fields go with the step
    they were made in or after, and repeated edits to them still merge, so
    a burst of typing stays one update. The rule is generic: it names no
    field or plugin. A step whose answer comes back
    moves the version the record builds on, and the next step pushes in
    the next round of the same sync. If a step conflicts, the later steps
    of that record wait behind it, and once the member settles the
    conflict what they keep goes as one update.
  - *Never losing a change.* A step goes only when it can go whole; when
    it cannot, the record's remaining changes go as one update with its
    current values, as before steps. So:
    - an owner change ends the step before it, since it goes as an
      operation of its own with the record's last update;
    - a step that sets a lookup to a record made offline that reaches the
      server only later ends before that change, and the lookup goes with
      a later update;
    - a step whose answer is lost is recognised when the server's copy
      holds the step's values, and counts as taken, rather than standing
      as a conflict against the member's own change; a conflict held for
      review over it, as a device before this rule held one, is released,
      as it is when the steps carry on over a server edit;
    - a server edit to other fields than the member's, by the office or
      by an automation or roll-up after the step's answer, moves the
      version the steps build on, and the steps carry on, each with its
      own reading;
    - a step the server refuses for anything but a version conflict, or
      answers without moving the version or keeping its values, would
      come back the same, so the record's changes go as one update with
      its current values, which the member's later edits change;
    - a change queued before the values of each change were kept, or a
      record whose unsent changes run past what one push reads, goes as
      one update;
    - a record made offline goes as one create with its final values,
      such as a visit made and marked Done offline arriving Done: there
      is no earlier server copy for a step to update.
  - *Read-only times.* A device never pushes a value its member may not
    write. So a timestamp field the member may read but not write (a
    write permission they lack) keeps the server's time: the device sets
    it offline, the push leaves it out, the server's automation sets it
    again at push, and nothing is stamped as the device's. Write access is
    not widened for this. Today an administrator cannot change the write
    permission of a plugin's fields (`objects.plugin_owned`), so Started
    at and Finished at stay writable; once role-based field-level security
    (#316) can make them read-only for a role, that role's times are the
    server's at push.
  - *The children cap.* A pin's children are kept in the pin's order of
    their parents, so when the cap cuts them off, the earliest visits keep
    all their checklist items.
  - *The bound is a shape check.* Installing checks that the filter's
    top-level `AND` conditions bound an indexed date field from below and
    above with date values. A bound under `NOT` or `OR`, or compared with
    `NULL`, does not count; a bound years ahead passes, and the cap is
    what limits what the pin keeps.
  - *How often pins run.* A sync asks `GET /sync/pins` after new
    definitions, after a reconnect, and otherwise at most every fifteen
    minutes by the wall clock, which keeps counting while the phone sleeps;
    a clock set back before the last time asks at once. A failing pins
    request never stops the sync, and the push of merged edits that
    follows still goes.

### 9. "On my way" texts

**On my way** sets the visit's status, then opens the phone's own
Messages app through an `sms:` link, in the form each OS documents, to
the client's mobile number with a prefilled message. The member reads,
changes and sends it; Limiara sends nothing.

- **The message** comes from a workspace template with merge fields from
  the visit, the job and the member (for example the member's first name
  and the workspace name). Merge fields resolve under the member's own
  access: a field the member cannot read, or can see only masked, is left
  empty, and nothing masked is ever put in a message. It is plain text, at
  most 300 characters after merging, with control and bidirectional
  formatting characters removed before it is encoded.
- **The number** comes from a phone field the member can read, never a
  masked one, and is reduced to a leading `+` and digits. With no readable
  number, the action still sets the status and says no message could be
  prepared.
- **Nothing is recorded as sent**, because the app cannot know. The status
  change is recorded as usual. A member may log the text as an activity.
- **On the web**, On my way sets the status only.
- **A messaging connector** that sends texts through a provider, with
  delivery status and replies, is deferred to its own ADR.

**As built** (Field Service 0.1.10, iOS; not yet checked on an iPhone).
The engine knows nothing of visits: any plugin's update quick action may
declare a `message`, the phone fields to try in order and a default text
per language (see [Plugin objects](../plugins/objects.md#messages)).

- **Who writes it.** The engine writes the message as the member through
  the ordinary record read, wherever the member's records are: on the
  server, in a standalone workspace on the phone, and on a synced phone
  from its replica, offline included, with nothing asked of the server.
  It answers a number and the finished text, or one of three reasons
  there is none: no number the member may use (`no_number`); on a synced
  phone, a record the message needs is not on the device (`not_here`); or
  the text cannot be written (`unprepared`), which is a stored template
  that no longer reads or a text that comes out empty. Messages is never
  opened blank. The answer is never cached (`Cache-Control: no-store`).
  The web shell never merges anything.
- **The number** is the first of the action's phone fields the member can
  read that holds one, Field Service's being the job's customer's, then the
  one typed on the job (§8): an optional `+` and 7 to 15 digits. Reading stops
  at the first character that is not a digit, a space, `-`, `.`, `(` or
  `)`, and at a second `+`, so two numbers typed in one field are never
  joined.
- **The template** is kept with the action. Only a member who manages
  objects (`objects.manage`) may replace the plugin's text with the
  workspace's own or put it back, in the Object Manager; the per-object
  customise right alone reads the text and is refused its change with the
  usual permission error. In a standalone workspace the one member is the
  administrator. The text is checked when saved (plain text, at most 500
  characters, at most 12 merge fields, only active fields that are text,
  email or phone) and survives the plugin's upgrades. If an upgrade
  leaves the workspace's text naming a field that no longer exists, the
  workspace goes back to the plugin's text and the change is audited with
  the reason `upgrade`. A field deleted or hidden meanwhile leaves the
  text as it is: that merge field reads as empty, and the editor flags
  it.
- **Merge fields** are <span v-pre>`{{member.first_name}}`</span>, <span v-pre>`{{member.name}}`</span>,
  <span v-pre>`{{workspace.name}}`</span>, <span v-pre>`{{record.<field>}}`</span> and, one reference away,
  <span v-pre>`{{record.<reference>.<field>}}`</span>, each optionally `|first_word`. The
  message says whose each of its numbers is, so
  <span v-pre>`{{record.job.client_name}}`</span> gives the name of whoever it is going
  to (§8), in the workspace's own text too. `|first_word` of them is how
  they are called: a person's first name, as Contacts has it, and an
  organisation's whole name ("Hi The Grand Hotel"), shortened only when
  the message would pass its limit. A client typed on a job may be
  either, and nothing says which: they are greeted by the whole name as
  typed ("Hi Maria Santos", "Hi The Old Bakery"), which is right for both,
  and so is a person saved without a first name. The greeting goes without
  a name only when there is none. A text that asks for the customer's first
  name by its own field gets the same answer, and any other field of the
  customer is left out while the message goes to someone else. A
  namespaced field on a referenced record
  (<span v-pre>`{{record.client.example.loyalty:tier}}`</span>) is read by the
  definitions, not by its dots. The engine has no masked field level yet:
  a field is readable or absent. When it gains one, a masked field must
  read as absent here.
- **Optional parts.** A part of the text between `[[` and `]]` holds at
  least one merge field and is left out whole when any merge field in it
  is empty, so a missing name never leaves "from" or "()" behind:
  <span v-pre>`Hi[[ {{record.job.client_name|first_word}}]][[, this is {{member.first_name}}]][[ from {{workspace.name}}]]. I am on my way.`</span>
  This is the one mechanism for a missing workspace or member name; no
  punctuation is tidied behind the writer's back.
- **The member's name** is never an e-mail address or a sign-in
  identifier. Sign-in keeps the identity provider's `name` (or
  `given_name`) claim as the display name when it gives one; a display
  name that holds `@`, equals the member's address or sign-in subject,
  looks like an identifier or has no letters reads as absent in a
  message. There is no profile to edit yet.
- **Plain text.** The finished text is one paragraph of at most 300
  characters, cut at a word where one is near and never between a
  character and its combining marks. Control and bidirectional
  formatting characters are removed; a zero-width joiner or non-joiner
  stays where it joins two characters, as emoji and several scripts need.
- **Language.** The workspace's own text, when there is one, serves every
  member whatever their language, and the editor says so; otherwise the
  plugin's text in the member's language, then the same language of
  another region, then English. A workspace text per language is on the
  roadmap.
- **Audit.** Preparing a message records nothing: no audit entry, no
  event, no history; it is a read. Changing the text is audited as
  `objects.quick_action.message_changed` with the reason (`edited`,
  `reset` or `upgrade`) and, for the text before and after, its SHA-256
  digest and length, never the text. The event carries the reason and
  whether the text is the workspace's own, and neither text nor digest.
- **Opening Messages.** Only the iPhone app opens Messages. The web asks
  the shell (`GET /api/device/message`), which says it can only there: a
  browser and the Android and desktop shells have no such command, and
  the action there only saves. The web builds no link: it hands the shell
  the number and the text (`POST /api/device/message`). The shell, in
  Rust, checks the number again, refuses a text that is not plain as the
  engine writes one (control, hidden, direction and private-use
  characters and line separators; the two joiners stay) or is over 300
  characters, percent-encodes the whole text and builds
  `sms:<number>&body=<text>`. That link must pass the system plugin's
  check of the one shape (the scheme, one number, `&body=`, only
  unreserved characters and whole percent-escapes, a length cap) to
  become the type its native call takes, and the Swift half checks the
  same shape again before it opens anything.
- **Where the action lives.** My day's next card and the record page run
  the same step after the action is saved, so they behave alike, in a
  standalone workspace as on a server. The notice says the message is
  ready in Messages only when the phone took the link; otherwise it says
  the message is written. Its **Open Messages** button asks the shell
  again with the same number and text. When the message could not be
  prepared, **Prepare message** tries again without running the action
  again. When the shell refuses the number or the text (`400`), which
  asking again cannot change, the notice says the message could not be
  prepared and offers no button. Android's `?body=` form follows with Android.
- **The preview** in the editor is the engine's own writing
  (`POST …/action-messages/{name}/preview`): the text is checked as a
  save checks it, merged and cut as a message is, with the
  administrator's own name and workspace and each record detail's label
  between ‹ ›. A text a save would refuse is refused the same way, and
  the editor says why before anything is saved; a text that comes out
  empty answers `unprepared`, as preparing a message does, and the
  editor says no message would be prepared. A workspace with its own
  text sees the app's current text beneath it.
- **Why 0.1.10.** Main carried two different manifests under 0.1.9 (the
  Confirm step, then the review's new default texts with optional
  parts). An install keeps its copy of a version, so only a new version
  makes existing workspaces pick up the new defaults.
- **Not yet checked on an iPhone.** The check to make: in the iPhone app,
  on a visit with a client phone number, tap **On my way**; Messages
  should open by itself to that number with the text written and nothing
  sent, and going back should show "Your message is ready in Messages".
  Then repeat with no phone number (no Messages; the card says so), and
  in aeroplane mode on a synced workspace (the text is still prepared).

### 10. Maps on the phone

A first-party native plugin, `device-maps`, shows a native map: MapKit on
iOS. Android follows with its own map when Android's field service work is
picked up.

- **Its capability.** It declares a new local capability, `device.map`:
  showing a native map view over the web view, with pins for records the
  web shell names by id. Like the other local capabilities, it grants
  nothing in the workspace.
- **Reading records.** The web shell passes the object, the record ids and
  the address field. The plugin reads names and coordinates through the
  engine as the signed-in member, so sharing, field-level security and the
  offline lease decide what it shows. Only coordinates the member can
  read are pinned; a masked address is never pinned or labelled. Records
  without readable coordinates are listed under the map, not pinned.
- **OS permission only when used.** Showing a map needs none. Showing the
  member's own position needs the OS's when-in-use location permission,
  asked the first time the member taps "Show where I am". The position
  stays in the map view; it is never written to a record or sent.
- **What leaves.** MapKit fetches map data for the area shown from Apple.
  Pins and their labels are drawn on the device; record content is not
  sent.
- **Directions** from a pin use the hand-off of §3.
- **Native code** maps the platform's calls onto bridge requests and back.
  It holds no business logic and names no object.

#### As built: today's visits on the iPhone

The first part is built, for the iPhone only: a **Map** button on the
Today card that lists today's visits. Other days, other lists, iPad and
Android are not offered.

- **The manifest says what is mapped.** A `list` card may declare `map`:
  the object's address field, its start, an optional end, and the status
  field ([objects](../plugins/objects.md#dashboard-cards)). The engine
  answers it only on a device, and only to a member who can read the
  address, the start and the status. The shell and the native code learn nothing of visits: "Next",
  finished and stopped follow the outcomes the status field already
  declares (ADR 0037 §1), and every other word is the object's own label or
  the app's catalogue.
- **The map is native; everything around it is the page.** The page leaves
  a rectangle free and the plugin lays an `MKMapView` over it, above the
  web view. The header, notices, list and details are web, above and below
  that rectangle, so they keep the app's text size, language, theme,
  keyboard and VoiceOver behaviour, and names and addresses need not be
  handed to native code to be listed. The mock-up floats the header and the
  sheet over the map. A web view cannot show part of itself above a native
  view that lies on it, and a map under a see-through web view would have
  to pass touches between the two. So nothing overlaps the map, and the
  sheet is not dragged. When a dialog, a drawer or the arrival question
  covers the rectangle, the map is hidden until it is gone.
- **The shell reads, not the page.** The page sends the object, the
  address field and up to 50 record ids in order, each with a look and the
  words said beside its name (its time and state). The shell reads names
  and coordinates through the engine as the member and hands the plugin a
  number, a label for VoiceOver, a look and a place for each pin: no
  record id, no address, no client. A record whose address is masked,
  unreadable or without coordinates has no pin. (2026-12-25: on iPhone an
  address without coordinates is looked up, and one found only by its
  street is marked approximate: ADR 0046 §4.4.)
- **One session for the page's life.** The page opens a session with its
  first records, under a word it makes up. The session stays open with no
  records and after a read that failed, so the page always hears what
  changes, that the workspace locked, and that a read works again. It ends
  only when the page leaves, when what allowed it ends, or in silence.
- **It goes with what allowed it.** Sign-out, a wipe, closing or switching
  the workspace and a page loaded again end the session and clear the map at
  once. A changed profile or plugin clears the map until it has been read
  again as the member now is, also when that happens during a read. A local
  change, a sync and the app coming back read it again; a read that fails, a
  locked lease included, draws nothing. While the workspace is locked the
  page shows no name or address either, until its records have been read
  again. A drawing the plugin refuses is handed to it again until it takes
  it.
- **A failure that may pass does not close it.** The card under the map is
  read again after 1, 2, 4 and 8 seconds, for 15 seconds from its first
  failure however often something else asks for it, and the map stays
  meanwhile. While the phone's files are locked (`409
  storage.workspace_locked`) the card and the map show no name; after the
  last try they stay so until the member tries again, the app comes back to
  the front or the shell, on an unlock, has read the map again. What the
  member typed on a `next` card is kept for the same record, and an action
  still being saved cannot be sent again, whatever the card showed since.
  Without an answer in 30 seconds it may be: at the version it was first
  sent at, so the engine refuses it as a conflict if the first was saved.
  The app remembers that version, in memory and past the card, until the
  action succeeds or meets that conflict, or the member switches workspace
  or signs out; a lock or any other refusal in between changes nothing.
  Both belong to one record: when another takes the card, nothing typed
  for the first can be confirmed on it. The page's own features, read every
  15 seconds and when the app comes back, are refused with the same code,
  never answered as an empty list. A read without an answer in 10 seconds
  counts as failing, but goes on for up to 30, as a first load does. From
  the first failure the page stays mounted for up to 60 seconds with the
  app in front, also while a read is still out, under a
  cover that hides all of it while the files are locked, and through a
  server or connection failure without one. Leaving the app stops that
  time, and coming back goes on from there, the time without an answer
  included, though the read itself starts over; only a read that succeeds
  starts it anew. Leaving never ends a first load or a switch of
  workspace. No key reaches the page under the cover, and focus
  returns to where it was after it. After the 60 seconds the page gives way
  to an error. Any other refusal of the card or the features, an answer
  that is not the API's, a card that is gone, a change of access and
  another workspace take effect at once.
- **The list and the pins change together.** After a change the shell reads
  the pins again and tells the page, also when no pin moved: the page reads
  its card again, so a new address, time, status or owner shows in the list,
  the numbers and Directions. Reading the card, a tap and the lease looked
  at again are not changes, so nothing goes round in a circle. An answer
  names the records it found with a position and those without; one in
  neither has not been read, and the page never says that it has none.
  The page names the record it shows, not a number, and a tap names the
  revision of the pins it was on, so new numbers never apply to old pins.
- **Hiding waits for nothing.** The map lies above the page, so the page
  says that something covers it, or that it is over, beside any read under
  way and again until the shell hears it, also after the page has left. An
  ended word draws nothing again. Of two views that cross, the later stays.
  The page stops repeating to a shell that always refuses, because silence
  ends the map all the same: the shell ends a session when nothing has
  waited for its next change for 15 seconds while the app is in front. A
  request the page gave up still waits up to 25 seconds in the shell, so at
  worst a map whose end was never heard stays drawn for some 40 seconds.
  Behind, iOS may run the app while the page's code stands still, so that
  silence does not count. A page whose session ended opens another once by
  itself, then at the member's tap.
- **The member's position.** The plugin has a location manager of its own,
  made at the first tap on "Show where I am", and asks for when-in-use
  permission then. MapKit draws the dot, and the app never receives, stores
  or sends the position the map shows. (With "While Using", the arrival
  prompt of §13 does compare positions with its addresses, on the phone
  only.) The answer to the shell is `shown`, `off` or
  `denied`, never a place. The map does not move or widen to the member:
  that would make Apple serve the area round them, and so tell it about
  where they are. A member outside the area shown sees no dot, and nothing
  more is offered for now. The dot stops while the map is covered or the
  app is in the background, and ends with the map. The page says the member
  is hidden only once the phone has said so, and that they are no longer
  shown when the permission is taken away in Settings. The arrival prompt (§13) keeps
  its own manager; iOS holds one location permission for the app, so an
  answer given here is also what the prompt finds.
- **Offline.** Pins, list, details and Directions work from the device's
  copy. The picture comes from Apple and may be blank, and the page says so.
- **The app switcher.** The app has no snapshot guard. A snapshot of the
  map screen shows numbered pins, and the list as any page of the app does.
- **A workspace on the phone only** has the same map: its grant includes
  `device.map` (ADR 0054 §2).
- **On the way** (note of 2026-12-25, decided by the product owner). After
  On my way, and after Messages (§9), the visit's own screen opens with
  the route on the map, about when the member arrives, the minutes and the
  distance by car, and Start navigation, Send message again, Start and Not
  going. The Next visit card opens it again while the visit is on the way.
  - *Which record* is the plugin's to say: a quick action declares a
    `journey`, the address it leads to and the action that takes it back.
    The shell, the kernel and the Swift know only of a record and its pin.
  - *Where to* is the address the card, the map and the arrival prompt use,
    found by the same code (§8): the visit's own, else its job's. A visit's
    own address that the member may not read ends the search, so there is no
    route and nothing is asked of Apple.
  - *Which maps* draw it is the shell's to choose, in one place as it starts.
    MapKit is the first engine and the only one yet; it is known to its own
    plugin and the adapter that starts it. The rest of the shell asks one
    trait (`Surface`) for a map, a route and its time, distance or reason,
    and the page is told only what the engine's company is called. The line
    is drawn by the engine and never handed over, since it begins where the
    phone is. A second engine needs two things first: the member's yes must
    record the company it was given for, and an engine that does not find the
    phone itself needs a source of positions.
  - *What the device can do* decides the screen, never which platform it is.
    Send message again is there only where the shell opens messages, and
    Start navigation only where it opens directions. Without a map the screen
    opens for either of the two, and nothing is asked or said to be wrong;
    with none of the three, On my way stays on the card. So an iPhone
    without a map has the screen, and the Android and desktop shells, which
    can do none of it, do not. A shell gains the screen by gaining an
    ability. One that did not answer has not said no: the page asks again.
    Without a map the card is read again as the screen opens and whenever
    the app is back in front. A browser does not open the screen.
  - *One route* is asked for when the screen opens, or when the member
    asks again: at most six for one showing of the map, all to the same
    record, twenty in an hour whatever is shown, and twenty seconds each.
    A showing ends when the screen is closed or the phone ends its map, and
    the next one counts to six anew; the twenty are counted in memory, until
    the app is closed.
    There is no tracking on the way and no background location. A route
    that is given up because the app went behind is asked for once more
    when it is back.
  - *What leaves.* MapKit sends where the phone is and where the visit is
    to Apple. So a route needs the workspace's yes to **Map positions**
    (`saved_ios`, ADR 0046 §4.4; the yes to the search is not one), also when the address has coordinates, the member's
    own yes, asked on this screen before the first route, and the location
    permission, asked by iOS at that moment. The shell keeps the member's
    yes for them and this workspace, with the arrival prompt's setting and
    like it never in the workspace or a backup, and takes it back in
    Settings → Navigation app. A no counts at once and ends a route under
    way; one the phone could not keep may be a yes again when the app is
    next opened, and the page says so. It reads both before iOS asks, and
    again after it, right before the phone sends anything; and nothing is
    sent for a map that no longer shows the place. The rule above, that
    the map never moves or widens to the member, does not hold on this
    screen: the map shows the whole route.
  - *What stays.* The position is MapKit's own: the Swift asks for a route
    from "the current location" and never asks where that is. The line it
    draws begins there; it is held by the map only, and goes with it. The
    answer is how long and how far, or why there is no route. The page,
    the engine, the server, the record and the logs get no position.
  - *Rounded and limited, not impossible.* How far the phone is from several places
    says where it is. So the shell rounds both numbers to what the screen
    shows, whole minutes and 100 metres (a kilometre from 100 on), leads
    one showing to one record, and counts routes over an hour. The yes is
    given in the page, as every setting is, so code that ran in the page
    could give it too. The rounding and the limits make working out the
    position from there coarser and slower, not impossible.
  - *The arrival time* is worked out from each route found, and always said
    with "about". The shell holds it, for the card, this screen and the lock
    screen alike (ADR 0054, "The arrival time"). When a later route cannot be shown for want of a signal,
    the screen says that the time is from before. It is kept in memory only, never on the record, and is gone
    once it has passed, the address changes or the visit is no longer on
    the way.
  - *Without a route* (no signal, no permission, Map positions off, no position)
    one sentence says why, and Start navigation still opens from the
    address. A position on the street only is said to lead to the street.
  - *Not going* puts the visit back to Scheduled, after one question. The
    engine's rules allow it; it sends no message. It is a quick action as
    any other, so it is also on the visit's own page, on every platform.
- **Limits.** The map shows what the card lists, at most ten records. A
  visit without an address of its own is placed at its job's site address
  (§8); one whose own has no position is never placed at its job's, which may
  have one. The arrival prompt (§13) asks at that same address and no
  other, so the phone never watches a place the card does not show. The Swift is compiled by CI
  only, and has not yet run on an iPhone.

### 11. The map view on the web

An object home can show its records on a **map**, for objects with an
address field, when the workspace has a map provider (§12). Pins use the
address's coordinates, only where the member can read them; records
without readable coordinates are listed beside the map, and a masked
address is never pinned. A
pin opens a card with the record's name, up to three fields and the
address actions. On the phone the web map is not offered; the device's
native map is (§10).

### 12. The map provider, and a narrowed boundary

The platform's rule is that no third-party JavaScript runs in the
authenticated web origin (ADR 0005, ADR 0011 §5). A provider's hosted map
script would break it. This ADR keeps the rule and narrows what it
allows for maps:

- **The renderer is ours.** The web map uses MapLibre GL JS, open source,
  added as a dependency at an exact version, bundled at build time into
  the web build and updated only through the normal dependency review.
  It runs in our origin as our code. The build uses MapLibre's
  distribution for a strict content security policy: its worker is a
  file of our own build, served from our origin (`worker-src 'self'`),
  never created from a `blob:` URL. The right-to-left text plugin, if
  used, is bundled the same way. MapLibre is never given a script URL.
- **Only data comes from the provider:** vector or raster tiles, the
  style document, sprites and glyphs. A style document is data. It may
  name only the configured provider's hosts; any other URL in it is
  refused when the style is loaded. In proxy mode the server rewrites
  every style, sprite, glyph and tile URL in the style to the proxy
  route and strips any key from it, so the browser never sees the key or
  the provider's address.
- **The administrator configures it.** A member with a new kernel
  permission, `maps.settings.manage`, sets the provider: a style URL or a
  tile URL template, the attribution text, and an API key. Attribution is
  shown as text, with at most one `https` link to the provider's own host.
  Every change is audited. Choosing direct mode (below) is audited as its
  own change, and members are shown that map data comes straight from the
  provider.
- **The key stays on the server** where the provider allows it. The key
  is held as a mediated secret reference, never returned by any route.
  By default the server proxies the provider: the browser fetches tiles
  from a first-party route under the workspace, and the server adds the
  key and fetches from the configured hosts only. The key is removed from
  logs, traces and error bodies, and any cache is keyed by workspace, so
  one workspace's tiles or style never answer another's. The page's
  content security policy then does not change.
- **The proxy is narrow.**
  - **Who:** only signed-in members of the workspace, rate-limited per
    member and per workspace. Its use is metered, not audited per tile.
  - **Where:** like direct mode, only hosts on the operator's list, over
    `https`, by URLs built from the configured templates. `{z}`, `{x}`
    and `{y}` must be integers in range for the zoom; font stacks and
    sprite names must be ones the loaded style names.
  - **Which addresses:** the check is made on the address actually
    connected to, after resolution, so a name that resolves elsewhere
    later (DNS rebinding) is caught. Private, loopback, link-local and
    cloud metadata ranges are refused, in IPv4, IPv6 and IPv4-mapped IPv6
    forms. No redirect is followed to another host.
  - **What comes back:** only tile, style, sprite and glyph media types;
    `image/svg+xml`, HTML and script types are refused. Each response is
    capped in size after decompression. Answers carry
    `X-Content-Type-Options: nosniff` and `Content-Security-Policy:
    sandbox`, and never a `Set-Cookie`.
- **When the provider forbids proxying,** the browser must fetch from the
  provider and hold a key. The trade-off is recorded here: that key is
  visible to every member, so it must be a browser key the provider
  restricts to the deployment's web origin and to reading map data, and
  the provider learns members' addresses and which areas they view.
  The web origin serves one document for every workspace of a
  deployment, so the content security policy cannot follow one
  workspace's choice. The deployment's operator lists the provider hosts
  allowed, for both modes; the policy's `connect-src`, `img-src` and
  `font-src` are computed from that list, and a workspace may choose
  direct mode only with a provider on it.
- **No provider, no map.** Without a configured provider the map view
  and map cards are not offered. Lists, the calendar, Today and the
  address actions work as before.
- **Desktop app.** The desktop shell shows the web map through the
  server's proxy while online, under its own `default-src 'self'` policy;
  direct mode is not offered there. Offline it shows the list.

The roadmap's non-goal, "arbitrary third-party JavaScript in the
authenticated web origin", stands. What changes is that third-party data
(map tiles and styles) may now be fetched into the origin, through our
proxy by default, or directly from hosts the operator lists.

### 13. Location privacy

- **No live location** is collected in any slice of this ADR. The member's
  position is used only inside the native map (§10) and the maps app the
  member opens (§3).
- **Later features that share it** (geofenced time tracking, live
  position on a dispatch board, §18) need each member's explicit opt-in,
  which they can withdraw at any time. An administrator cannot opt a
  member in. Sharing shows on the member's device while it is on, works
  only during their working hours or a visit in progress, and keeps
  positions for a bounded time set by the workspace and stated to the
  member.
- **Client addresses and coordinates** are personal data, classified
  under ADR 0038 like any other.

#### The arrival prompt

When the member arrives at a visit, the phone asks whether they are
starting it. Arriving is never taken to mean starting: being at a client's
address may be for something else, too early, or for another job. The
arrival itself changes no record, sets no status (not even "arrived") and
is not stored. Only the member's own "Start" does anything.

- **Off until the member turns it on,** per device, in the phone's
  settings, and they can turn it off at any time. An administrator cannot
  turn it on for a member. Turning it on explains what it does, then asks
  for the OS permission it needs: on iOS, location "Always", because the
  prompt must work with the app closed. With "While Using" only, it works
  while the app is open, and the setting says so.
- **The position never leaves the phone.** The OS watches a circle around
  each visit's coordinates (region monitoring) and tells the app only that
  the member entered one. Nothing records where the member was, and
  nothing is sent to the workspace, the server or the client. This is
  not location sharing under the paragraph above, and not time tracking.
- **Which visits.** Only visits on the device (§8) assigned to the member,
  for today, not yet started, done or cancelled, whose address has
  coordinates the member can read (§2: never a masked address). A visit is
  watched from an hour before its start to its scheduled end. The OS
  limits how many circles an app watches (20 on iOS), so the next ones in
  time order are watched, and the set is renewed when today's visits
  change, at midnight, and on sign-out, wipe or a locked lease, when every
  circle is removed.
- **The radius** is 150 metres by default, which the member may change
  between 50 and 500.
- **The prompt is a question.** If the app is open, a sheet: "Are you
  starting [visit]?" with Start job and Not now, neither chosen in advance
  and neither triggered by a timeout. If it is closed, a local
  notification that says only "Are you starting your next job?" with the
  same two actions; it names no client and no address on the
  lock screen unless the workspace allows names there (as §17's Live
  Activity). Start requires the device to be unlocked.
- **Start is the normal action.** Accepting runs the visit's Start quick
  action through the local command bridge as the member, under the same
  permissions, validation, version check, history and audit as a tap in
  the app; offline it queues like any change (§8). The start time is the
  time the member accepted.
- **Declining, dismissing or ignoring** the prompt all mean no: nothing
  changes and nothing is recorded. The visit is not
  offered again that day unless the member leaves and comes back after
  its start time.
- **Two visits at one place.** The question names none of them: "Are you
  starting a job here?" lists the visits due, and the member picks one, or
  none.
- **Coordinates** come from the address field. Until geocoding exists
  (open questions), the member can set them on the phone with "Use my
  current location" on the address, or by placing a pin on the map (§10).
  (2026-12-25: otherwise a position looked up on the phone serves, when it
  is the address's door and not only its street: ADR 0046 §4.4.)
- **Native code** registers circles and shows the prompt; which visits are
  watched, and starting one, are decided in Rust through the bridge. The
  plugin declares a local capability, `device.arrival`, granted per
  workspace (ADR 0040).
- **Leaving.** Offering "Finish this visit?" on leaving the circle is
  deferred.

**As built** (#367, Field Service 0.1.11, iOS only; the Swift half is
written but not yet run on an iPhone).

- **The split.** The native plugin `device-arrival` holds
  `device.arrival` and nothing else. It is handed circles (an opaque
  token, a centre, a radius, a window) and a question's words, asks iOS
  to watch them, and reports "entered *token*", "left *token*" or
  "answered *token*". It names no object and holds no rule. Only the
  shell's own plugin may hold the capability: a plugin an app adds that
  declares it is refused (`device.capability_shell_only`), since the
  centres come from the member's records and a reported answer is taken
  as the member's. `platform-device` (`arrival`)
  decides which circles, reading as the member; the plugin says what
  they are for in its manifest's `[[arrival_prompts]]`
  ([plugin objects](../plugins/objects.md#arrival-prompts)): the object,
  the action, the start, end and address fields, and the four texts per
  language. So "Start job" is the plugin's text, not the shell's or the
  web catalogue's (a change from ADR 0042 §6, which put it in a native
  string catalogue), and no migration was needed.
- **Where it asks** is the address the visit's card shows (§8): the
  visit's own or, only while that is empty and the member may read that it
  is, the job's. A visit whose own address is hidden from the member, or
  has no coordinates and was not looked up to its door on the phone
  (ADR 0046 §4.4), is not asked about (Field Service 0.1.18; until then the
  job's coordinates were used).
- **Granted per workspace** means the workspace enabled a plugin that
  declares a prompt (ADR 0040 §1). A local workspace has it as a signed-in
  one does ([ADR 0054](0054-notifications-the-phone-writes.md) §2).
- **The setting** is kept with the device's stored session, or the local
  workspace's entry on the device: per member and workspace, never
  synced, never in a backup. Signing out drops it.
- **What iOS holds** outside the replica's protection: for each watched
  circle, its centre, radius and an identifier
  (`<token>.<not before>.<not after>.<question>.<start>`), in iOS's own
  region list; and the question's words in the app's preferences. The
  token is a keyed digest made on the device with a key that is dropped
  when the prompt is turned off. All of it is removed when the prompt is
  turned off (whether or not the workspace can be read at that moment),
  on sign-out, wipe, a locked lease, and when the workspace is closed or
  deleted. Quitting the app removes nothing: the member is still signed
  in, and the phone still asks. A circle's own window makes it inert
  after the visit's end, or the end of the lease if that is sooner; its
  centre and the window's times in its identifier then stay in iOS's
  region list until the app next runs, when the plugin removes every
  circle whose window is over, at any launch, in the background too.
- **A launch behind a locked phone** (iOS starts the app in the
  background on entering a circle) cannot tell what is open, so the list
  is unknown and what iOS holds is left alone: the plugin reconciles
  nothing until the app has handed it a list. When the app is first seen
  on the unlocked phone it tries again to reopen what the launch could
  not (the signed-in workspace, or the local one the launch was set to
  start in); only if nothing is open then is the list emptied. A local
  workspace the member has to open by hand has its circles emptied at
  that moment and watched again once they open it.
- **The notification** carries the question and the token as its
  identifier: no record id, name or address, and no `userInfo`.
  Start is marked as needing the unlock; the plugin also tells the app
  no answer while protected data is unavailable.
- **A stale answer** resolves, as the member, to the records the action
  would still run on. None left: the app says there is nothing to start.
  Otherwise the ordinary quick action runs and refuses as it would from
  the card.
- **In the app** the sheet asks "Are you starting a job here?" and lists
  the visit or visits by name, rather than a sentence with the visit's
  name in it.
- **Differences from the text above.** The set is renewed whenever the
  app runs (on a change, a sync, every five minutes, and when it comes
  to the front), not at midnight by itself: a phone not opened that day
  watches nothing new. A member already inside a circle when it starts
  being watched is not asked. With "While Using" the plugin compares
  positions with the circles itself while the app is in front; it keeps
  none, only which circles the phone is inside. Names on the lock screen
  are not offered. These are listed in the
  [roadmap](../roadmap/README.md).
- **Asked once.** A place asked about, whatever the answer (Not now,
  closing the sheet, ignoring it), is not asked about again until the
  phone has left the circle and entered it again after the start of the
  earliest visit there, as the text above says.
  With "While Using" a position at the circle's edge neither enters nor
  leaves it: leaving needs 50 metres beyond the radius, or the
  position's own uncertainty if that is more, and two questions about
  one place are at least five minutes apart.
- **What was asked outlasts the app** (23 December 2026; written, not
  yet run on an iPhone). iOS ends the app and starts it again in the
  background for each entry and each leave, so a memory held only while
  the app ran was lost, and the next entry asked again. Three things
  were lost: which places were asked about, whether the phone had left
  each since, and when each was asked (the five minutes).
  - **One owner: the plugin.** When iOS reports an entry or a leave
    behind a locked phone, the shell can read neither its stored session
    nor a workspace's file, so it has nowhere of its own to answer an
    entry from or record a leave in. The plugin keeps the memory itself,
    where it can be read then; the shell keeps no copy that outlasts the
    app. The shell's own guard stays as it was, in memory for one run,
    and after a restart takes the plugin's word.
  - **What is written:** for each place asked about and still watched,
    its circle's token, whether the phone has left since, and the end
    of the circle's window (already in the circle's identifier). No
    position, no address, no record id or name, and no time of arriving
    or leaving: when a place was asked about is not written. The file
    is the app's own, outside the replica's protection as the circles
    are, readable once the phone has been unlocked since it was
    switched on, in a folder marked to be left out of the phone's
    backups before anything is written in it.
  - **The file's own times, an accepted residual.** The file is
    rewritten at each entry that asks and each leave. The plugin sets
    the times an app can set, created and modified, of the file and of
    its folder, to one fixed date after every change. The time the file
    system records for the last change to the file's and the folder's
    own entry cannot be set by an app. So someone who can read the
    app's files learns, from that time, when the phone last entered or
    left one of the watched places, and from `left` which of the two it
    was. This is accepted: it is one time, not a history, it names no
    place by itself, and it goes when the file does, no later than the
    first run of the app after the window.
  - **What it tells** someone who can read the app's files, beside
    that time: that the phone reached that many of today's watched
    places, and for each whether it has left and when its window ends.
    The token is the keyed digest the circle already has, and names
    nothing without the device's key, which is in the keychain and is
    dropped when the prompt is turned off. Someone who can also read
    iOS's own region list, where the same token stands beside the
    circle's centre, learns that the phone was at that centre at some
    time since the window opened. Hashing the token again would not
    prevent that: the plugin has to match the two behind a locked
    phone, with nothing but what is on the phone. It adds no place to
    what iOS already holds for the circle (above), and only what the
    member may read reaches the device at all (ADR 0024 §4). As in
    [ADR 0054](0054-notifications-the-phone-writes.md) §3, what the app
    cannot remove while it is not running stays until it next runs:
    here, no longer than the window.
  - **Per member and workspace** because the token is: it is made with
    the key kept with the member's setting, so another member's
    circles, another workspace's, or the same member's after turning
    the prompt off and on, have other tokens.
  - **Forgotten wherever the circles are removed, by the same list.**
    Each watch list makes the memory hold only the places on it, with
    their windows as they are now, and an empty list removes the file:
    so signing out, a wipe, a locked lease, turning the prompt off, a
    disabled plugin, and closing or deleting the workspace forget
    everything, and a visit started, done, cancelled, deleted or moved
    off today forgets its place. If the plugin cannot make the memory
    follow a list, it refuses the list after removing the circles, and
    the shell hands the list again every ten seconds until it is taken.
    A list that never arrived (the app ended first) is handed when the
    app is next seen unlocked, and the next member's first list removes
    what is not theirs. A launch forgets only the places whose window
    is over, which needs no list: until the app has said what is
    watched, nothing else is touched. At most 40 places are kept; past
    that the one whose window ends first goes. A file that cannot be
    read on an unlocked phone is removed, so the phone asks again
    rather than never.
  - **A leave is written first,** in iOS's own callback, before the app
    is told and before anything else runs: iOS may have started the app
    only to say it.
  - **A leave iOS did not report.** Without a leave a place is not
    asked about again until its window ends, and visits at one address
    with overlapping windows share a circle that lasts until the last
    of them ends. So at each launch and each watch list the plugin asks
    iOS which side of its circle the phone is on, for each place asked
    about and not known to be left (`requestState(for:)`, iOS 5), and
    takes "outside" as the leave (`didDetermineState`, iOS 7, which
    iOS also calls at each crossing: a leave is kept once).
  - **Asked means shown.** In the background the place is marked only
    if the question's words can be read, and the mark is taken back if
    iOS refuses the notification.
  - **"While Using"** has no entries or leaves from iOS while the app
    is closed. After a restart, a place asked about and not left since
    counts as one the phone was inside: the first position clearly
    outside it (the same 50 metres) is the leave, and the next entry
    asks.
  - **Still not kept.** The five minutes between two questions hold
    within one run of the app only. A leave iOS did not report is
    found only if the app runs, or is handed a list, while the phone is
    still away: if it next runs on the way back in, the place is not
    asked about again in that window. With "While Using", a member who
    leaves and comes back with the app closed both times is not asked
    again: nothing saw them leave. Before the phone's first unlock
    since it was switched on the memory cannot be read: an entry asks
    nothing then, and a leave then is not recorded. If the file cannot
    be written, the member is asked all the same and may be asked once
    more at the next entry. A local workspace the member has to open by
    hand has its list emptied when the app is seen with nothing open
    (above), and what was asked goes with it: a member still at the
    place is not asked on reopening it, since nothing enters a circle
    from inside, but one who then leaves and returns before the visit's
    start is asked.
  - **The rule in two languages.** The rule is `AskedPlaces` in
    `platform-device`, tested there against a table of cases
    (`crates/platform-device/tests/asked_places.json`) and through the
    controller with a stand-in for the native half. The Swift half does
    not call it: it has the same rule written again
    (`AskedPlaces.swift`), checked by reading. Running the same table
    against the Swift in CI is on the
    [roadmap](../roadmap/README.md), with the privacy manifest the
    file-time calls need.
- **iOS versions.** Region monitoring and the notification need iOS 13;
  the authorization status is read through the iOS 14 API where it
  exists; time-sensitive delivery is set on iOS 15 and later and takes
  effect with the entitlement the app carries since ADR 0054's reminder.

### 14. Quotes, invoices and payments

- **Quotes** are those of ADR 0037 §10: products, price lists and quotes
  with line items. A job gains a quote lookup when they exist, and a
  quote may be converted into a job.
- **Invoices and payments** (card payments, including on the phone, for
  example through Stripe and Tap to Pay on iPhone) need their own ADR. They
  are not in this one.

### 15. Out of scope for the open core

A customer-facing portal, where clients approve quotes, pay and book
visits, is out of scope for this ADR and for the open core.

### 16. Setup wizard and sample data

- **First run.** A new workspace offers a short wizard: choose the kind of
  business, enable the features it needs, import contacts from CSV with a
  preview (#210), invite members, and create a first job. Every step can
  be skipped and resumed later from Settings.
- **Kinds of business are declared.** A manifest may declare a `[setup]`
  entry: a label, the plugins it needs, its apps and its first-record step.
  The shell names no business kind of its own.
- **Through the normal paths.** Enabling goes through the installer, and
  enabling is the grant of ADR 0040. Importing goes through the import job.
  Inviting uses OIDC sign-in and creates no password. Each step needs the
  permission it would need outside the wizard.
- **Members.** A standalone workspace on the device skips inviting.
- **Sample data.** A manifest may declare sample records as data. A
  **sample workspace** is a separate workspace filled with them, so sample
  records never mix with real ones. On the device it is a local standalone
  workspace, as the demonstration workspace is.

### 17. Later on iOS

These come after the field service plugin and My day:

- **A Live Activity** for the visit in progress, on the lock screen and
  in the Dynamic Island. It shows only "Visit in progress" and the elapsed
  time, unless the workspace allows more (the client and the start time),
  and never a masked value. It is updated by the app on the device only,
  never by push, since notifications carry no content (ADR 0030). Like
  the widget, it ends on sign-out, wipe and a locked lease.
  *(2026-12-23: designed in
  [ADR 0054](0054-notifications-the-phone-writes.md), with a reminder
  before the next visit; the client's name there is deferred.
  2026-12-25: it also shows "On the way" after On my way.)*
- **A next-visit widget**, from the replica, through a native plugin with
  `device.replica_changes`. The widget's snapshot (the next visit's
  client, time and locality) is a copy outside the replica's protection,
  handled as the OS index is (ADR 0034 §7): off unless the workspace
  allows it, and removed on sign-out, wipe and a locked lease.
- **App Intents:** "What's my next job?" through the assistant bridge
  (`assistant.v1`). A manifest may declare **assistant shortcuts**, a
  phrase and a query over exposed objects, which a native assistant
  plugin offers without naming any object. This needs an amendment to
  ADR 0034. Writes, such as "Start my visit", use the bridge's two-step,
  confirmed writes, every time. Intents that read or write records need
  the device unlocked (the intent's authentication policy on iOS).
- **CarPlay** is deferred.

Each records the minimum iOS version it needs.

### 18. Later for everyone

- **A dispatch board:** members as rows, time as columns, with an
  unscheduled jobs panel to drag from.
- **Route optimisation** of a member's day, through a provider, as an
  integration plugin.
- **Geofenced time tracking,** under §13, beyond the arrival prompt.
- **Appointment booking** by staff: bookable services with durations and
  buffers, and free slots from members' calendars and travel time.
  Booking by customers stays with the portal (§15).
- **Recurring jobs** and job templates with checklists.

### 19. Slices

1. **The address field and Open in Maps.** The type in the engine, both
   stores, the query language, formulas, search, history, replicas and the
   Object Manager; the form; Open in Maps and Directions on the web and in
   the device shell with the per-device choice.
2. **The calendar view.** `calendar_start` and `calendar_end`, day, week
   and month, the phone's agenda, rescheduling with version checks and
   field-level security.
3. **Today and dashboard cards.** `[[dashboard_cards]]`, the four
   presentations, workspace cards from reports, personal order, replica
   answers.
4. **Apps, part one** (#365). `[[apps]]` in manifests, the launcher,
   rail, top bar and phone switcher, member and device defaults,
   deep links, apps in the contribution endpoint and the bridge, and
   Today per app. Sales declares its app.
5. **Apps, part two: the app builder and the workspace layer.** Workspace
   layers over plugin apps with "Reset to shipped", copying a plugin app,
   bespoke apps built in Settings, and their metadata versions, audit and
   events; the `app_policy` extension point.
6. **The Field Service plugin.** Request, Job, Visit and Checklist item,
   the conversion, quick actions, validation, rollups, reports, apps,
   cards, areas and role templates. The Contacts lookups follow ADR 0035's
   migration, as Sales' do; signature and photos follow #198.
7. **My day on the phone.** The Jobs home, the next visit card, device
   pins, On my way with `sms:` and the message template, offline queuing
   and conflicts.
8. **The web map.** The provider settings and permission, the proxy, the
   bundled renderer, the style check, direct mode with the operator's host
   list and the computed policy, the map view and map cards.
9. **The native map on the phone.** `device-maps`, `device.map`, MapKit
   with pins and "Show where I am".
10. **Setup wizard and sample data.** `[setup]`, the wizard, CSV import
    with preview, invitations, sample data and the sample workspace.
11. **iOS later.** The Live Activity, the widget, assistant shortcuts with
    the ADR 0034 amendment.
12. **Later items** (§18), each with its own design note or ADR.

**First version** (one person, offline, on the phone), in this order:
address field (1); calendar (2); apps, part one (4), with Sales
declaring its app; Today (3); the Field Service plugin (6), declaring Jobs;
My day (7); the native map with "Use my current location"
(9); the arrival prompt (§13); setup wizard and sample data for a
standalone workspace (10); then the app builder and workspace layer (5),
the web map (8) and iOS later (11).

In a standalone workspace there is one member and no server, so apps part
one uses the device's choice and the member's own default, kept in the
workspace's local preferences, on the device first and kept on the server
for members of a server workspace; role defaults come only through an app
policy.

Each slice:

- runs on both stores (PostgreSQL and SQLite), with conformance tests on
  both;
- runs on the web and in the device shell over the replica;
- keeps forced row-level security on every new tenant-scoped table, with
  `tenant_id` and tenant-first indexes;
- audits every administrative change and publishes versioned events;
- has a Playwright journey at desktop width and at 390 points wide, with
  denied, empty, loading and conflict states;
- follows §20: formats from the member's locale, addresses by country,
  strings ready for translation and layouts that flip right to left;
- records any validation it cannot run here, with the command and what
  blocked it.

### 20. Internationalisation

Every slice is built for more than one language and country from the
start, so field service never needs retrofitting. The full platform work
(translated shell strings, the translation workbench, right-to-left
layouts, locale-aware search) is #186; this section is what field service
needs on its way there.

- **Whose locale.** A member's language and region, kept apart from their
  time zone (ADR 0019, #209). In the first version, a standalone workspace
  on the phone, they are the device's: iOS's language and region settings,
  read through the shell. Later a member may set them per workspace.
- **No hard-coded format.** Dates, times, numbers, currencies, durations
  and distances are formatted for the member's locale (in the web shell
  through `Intl`, never a fixed locale such as `en-GB`): 12 or 24-hour
  clocks, the first day of the week in the calendar (§4), decimal and
  grouping marks, and kilometres or miles from the region.
- **Addresses by country.** The address field (§2) keeps the same parts
  everywhere, but the form orders and labels them by the address's
  country (postcode or ZIP code, county, state or province, a region that
  is required or not), and the display formats them the way that country
  writes addresses. Country names come from the locale, not a list in
  English. Hand-off links (§3) send the parts unchanged.
- **Phone numbers** are stored in international form and shown in the
  member's national form; "On my way" (§9) dials and texts the
  international form.
- **Strings.** New strings in the shell and in native code are written
  for translation from the start: no text built by joining sentence
  pieces, plurals through the platform's plural rules, and room for longer
  words in buttons and cards at 390 points wide. Plugin-declared labels
  (objects, fields, statuses, quick actions, cards, apps) are metadata that
  the workbench of #186 translates. The arrival prompt (§13) and other
  notifications are written by the phone in the member's language.
- **Right to left.** Layouts use logical properties (start and end, not
  left and right), so a right-to-left language flips correctly; the map
  renderer's right-to-left text support is bundled (§12).
- **Sorting and search** of client names follow the locale (#186).
- **Languages.** English and European Portuguese (`pt-PT`) ship first:
  the first customer is in Portugal. Catalogues are drafted by an agent
  and checked by a second, independent agent, with the customer's own
  review following (ADR 0042 §8). Until those land, English is the only
  shipped language, but nothing in field service assumes it.
- **The customer's own words.** Any label can be relabelled per workspace
  and per language, the plugin's shipped ones included (for example
  `Ordem de trabalho` for job). API names and table names (`request`,
  `job`, `visit`) stay the same and in English (ADR 0042 §4).

## Alternatives considered

- **A field service module in the kernel.** Rejected: the kernel stays
  domain-neutral, and every piece field service needs is useful to other
  objects.
- **A provider's hosted map script on the web.** Simplest, and how most
  providers expect to be used. Rejected: it runs third-party code in the
  authenticated origin, with every member's session.
- **Maps in a sandboxed iframe** on another origin (ADR 0005's escape
  hatch). Kept in reserve: it isolates the script, but pins and cards
  would cross a message boundary, and keyboard and screen-reader use of
  the map would suffer.
- **An SMS provider for On my way.** Rejected for now: it needs a
  provider, numbers, consent and costs, and the member's own phone already
  sends texts.
- **Apps as areas.** Rejected: ADR 0039 keeps access and navigation apart,
  and changing a menu must never change access.
- **A visit's assigned member as a separate lookup.** Rejected: owner
  already drives private sharing, "mine" and the replica, so the owner is
  the assignee.

## Consequences

- Every engine object gains an address type, a calendar view, cards and a
  place in apps; Sales uses all four.
- The content security policy of the web origin may now name map hosts,
  from a deployment list, in direct mode only. The proxy is a new
  outbound path from the server and is treated as one: narrow, metered and
  reviewed.
- A new local capability, `device.map`, and a new kernel permission,
  `maps.settings.manage`.
- Manifests grow `calendar_start` and `calendar_end`, `[[dashboard_cards]]`,
  `[[apps]]`, device pins, `[setup]` and sample data; the manifest's limits
  and installer checks extend to them.
- Field service depends on ADR 0035's migration for its links to people
  and organisations, as Sales does. Until then requests and jobs keep the
  client's name and number in their own fields.
- Sales slices not yet started wait while field service slices run.

## Open questions

- **Geocoding.** For the first version (offline, no server) only the
  device can do it, and until then coordinates come from the member's
  current location or a pin (§13). Later: should addresses gain coordinates automatically: on the
  device through the OS (which sends the address to the platform's
  provider), or on the server through the configured map provider? Either
  needs the administrator's consent and a note to members. Server
  geocoding would make the provider a processor and geocoding a purpose
  under ADR 0038, and would need a workspace opt-in.
- **Workspace time zone.** Should the calendar, Today and "today's visits"
  follow a workspace time zone rather than the device's, for members who
  travel?
- **The proxy's cost.** Proxied tiles pass through the deployment. Should
  hosted deployments cache tiles, where providers allow it, and should a
  workspace's map use count against a limit?
- **Checklist templates.** Should job types with checklist templates come
  with the plugin's first version, or with recurring jobs?
- **Android.** When does Android's native map and My day follow?
