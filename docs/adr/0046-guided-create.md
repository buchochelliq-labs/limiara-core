# 0046: Guided create

## Status

Proposed (2026-12-13). A design decision only: nothing in it is built yet.
Builds on ADR 0045 (the customer model), ADR 0041 (field service: §2 the
address field, §12 the map provider, §13 location privacy), ADR 0023
(composite writes), ADR 0036 (record drafts), ADR 0038 (personal data
protection), ADR 0028 (lookup filters), ADR 0032 (quick actions and
global New), ADR 0033 (plugin-declared objects), ADR 0024 (Limiara on the
device), ADR 0031 (device-assigned record ids) and ADR 0042 (languages).
Tracked in issue #387, whose screen designs this ADR follows.

Agreed in discussion (2026-12-13):

- Guided create is a generic platform feature that plugins describe, not
  a Field Service screen. Field Service's **New request** is the first.
- Until a workspace's customer objects (ADR 0045) are in service, the
  customer step fills the request's text fields instead.
- The address step fills in as much as it can from the platform's own
  address data: MapKit on the iPhone first, and the equivalent on other
  platforms. Address lookup is a workspace opt-in.
- On the work: reported by is fixed on the request, the client is on the
  job, and the on-site contact is per visit (ADR 0045 §6).

## Context

Logging a request today means creating the client and their address
first, then linking everything by hand. ADR 0045 adds accounts, contacts,
properties and the relationships between them, which is the right model
and more records to make. A one-person business on the phone needs to say
"Ana Silva, leaking boiler, Rua das Flores 12, 3.º B" once and have the
right records made and linked.

Salesforce does this with screen flows and guided actions that an
administrator builds. That is a large tool to build first. The need now is
a small number of journeys that plugins ship and that follow the member's
permissions exactly. Workspace-built journeys can follow on the same
model.

Addresses are the slowest part to type and the most often wrong. The
phone platforms already offer address search and lookup: MapKit on iOS
with no key, and the platform `Geocoder` on Android. Using them is the
difference between typing seven address parts and picking one suggestion.
Every lookup sends what the member types to the platform's provider, so
it is personal data processing under ADR 0038, which ADR 0041 left as an
open question. This ADR settles it.

## Decision

### 1. What a guided create is

A plugin declares a guided create for one of its objects in its manifest:
a label, the object it makes, its steps, and what to offer afterwards.

- **It appears where New does.** In an app whose plugin declares one for
  an object, New on that object, the app's New button and global New
  (ADR 0032) open the guided create. **Use the full form** is always one
  tap away, and members with the right to create the object but not the
  related records go straight to the full form.
- **It is one screen at a time on the phone** (full screen, 390 pt
  design) and a side panel on the desktop, with Back, a step indicator,
  and the step's title as the panel's heading.
- **It creates everything at the end**, in one composite request (§6). No
  record exists until the member confirms the review.
- **It is a draft while it is open.** Progress is kept as a record draft
  (ADR 0036), encrypted and expiring as drafts do, so a member interrupted
  by a call comes back to it.

### 2. Steps

Steps are domain-neutral kinds. A plugin combines them; it cannot add new
kinds or run code.

| Kind | What it does |
| --- | --- |
| `pick_or_create` | Find an existing record of one or more objects, or make a new one from one of the step's **create options**. |
| `place` | Find or make a record that holds an address field, with address lookup (§4) and matching (§5). |
| `fields` | Ask for some fields of the record being made. |
| `optional_record` | Offer to make one more record, such as a Sales opportunity, only when the object is in service (an optional dependency, ADR 0035 G18). |
| `review` | Show what will be made and linked, with Change on each part. Always last; added if not declared. |

- **Create options** are small templates: the records to make, the
  fields to ask, values to set, and references between them
  (`@{account.id}`), as composite operations already use. The member sees
  one form; underneath, New individual makes an account and a contact
  (ADR 0045 §5).
- **Steps set the main record's fields** through a `sets` map, from what
  a step picked or made (`account = "@customer.account"`).
- **A step can depend on an earlier one.** The property step lists the
  chosen account's properties first; the review describes what every step
  will do.
- **Fallbacks.** A step may name `fallback_fields` used when one of its
  objects is not in service in the workspace. Field Service uses this to
  fill `client_name`, `client_phone` and the request's address before
  ADR 0045's objects are in service.
- **Limits.** At most 8 steps, 4 create options per step, and 10 records
  made in all, so a guided create always fits in one composite (25
  operations).

### 3. Field Service: New request

1. **Who is the customer?** (`pick_or_create` over Account and Contact)
   - Search by name, telephone or email; a contact result shows their
     account ("Ana Silva · Silva household").
   - **New individual**: first and last name, mobile, optional email.
     Makes a Consumer account, the contact with it as their Account, and
     their direct Account contact (ADR 0045 §5).
   - **New business**: business name, telephone, optional email, and the
     person to deal with, if any.
   - Duplicates are offered before anything new is made (§5).
   - Sets the request's `account` and `reported_by`.
2. **Where is the work?** (`place` over Property)
   - The account's current properties come first ("Flat 3B, Rua das
     Flores 12 · Tenant").
   - Otherwise the address lookup (§4), **Use where I am now**, or **Type
     it in myself**.
   - A new property asks how the customer relates to it (Owner, Tenant,
     Occupant, Managing agent) and makes the Property contact. If the
     property has no primary contact, the customer becomes it, and the
     review says so.
   - Sets the request's `property`.
3. **What's needed?** (`fields`) A title, a description, the preferred
   dates and how they got in touch (the request's existing fields).
4. **Also track it in Sales** (`optional_record`, when Sales is on): an
   opportunity for the same account.
5. **Check and create** (`review`): each part with Change, and a plain
   list of what will be made ("a new customer, Ana Silva; a new
   property, Flat 3B, Rua das Flores 12, with Ana as tenant and primary
   contact; the request, linked to both").

Afterwards: links to the request, the customer and the property, then
**Book an assessment visit**, **Turn it into a job** and **Text the
customer that we've got it** (the phone's Messages app, as ADR 0041 §9).

### 4. Filling in from the address

The `place` step fills in everything it can from one address lookup. The
member types the start of a street or postcode, or uses where they are
now, and picks one result.

**What is filled in from the result:**

| Filled in | From |
| --- | --- |
| Line 1 (street and number) | the result's street and number |
| Line 2 (floor, flat) | the result's sub-premise when the provider gives one; otherwise left for the member, with the cursor placed there |
| Locality, region, postcode, country | the result's parts; country stored as its ISO code |
| Latitude and longitude | the result's coordinates |
| The property's name | line 1, and line 2 when present ("Rua das Flores 12, 3.º B") |
| The property's Type (ADR 0045 §2) | suggested, never assumed: Flat when there is a floor or flat, Commercial unit when the result is a business, otherwise none until the member picks |
| Parent property | offered when there is a floor or flat and a Building property at the same street address exists (§5), or **Also add the building** |
| An existing property | offered instead of a new one when one matches (§5) |
| The new individual's billing address | **Same as the property** ticked for a new Consumer account |

Every filled value is shown and editable on the step before the member
goes on; a small map shows the pin, which the member may drag (the
coordinates follow; the address parts do not change). Nothing is saved
until the review is confirmed.

**Where the data comes from:**

| Where | Suggestions while typing | Turning a pick into parts and coordinates | Use where I am now | Key |
| --- | --- | --- | --- | --- |
| iPhone | MapKit `MKLocalSearchCompleter` (iOS 9.3) | `MKLocalSearch` (iOS 6.1); parts from the map item's placemark | `MKReverseGeocodingRequest` (iOS 26), else `CLGeocoder` | none |
| Android | none from the platform | `Geocoder.getFromLocationName` with a listener (API 33), else the blocking call off the main thread; parts from `Address` (including `getPremises` and `getSubThoroughfare`) | `Geocoder.getFromLocation` | none; offered only when `Geocoder.isPresent()` |
| Web and desktop | the workspace's map provider, through the server (§4.1) | the same | the browser's location, then the provider | the provider's, held on the server |

- **The iPhone comes first.** The app's deployment target is iOS 14, so
  every call is guarded by `#available` for the newer APIs, and the
  minimum versions above are recorded in the device docs. The structured
  parts (street, number, postcode, locality, region, ISO country) come
  from the placemark, which Apple has deprecated in favour of `MKAddress`
  and its representations (iOS 26). Those give full and short address
  strings, city and region, but not yet a postcode or street number
  separately. The app reads the placemark while it is available and the
  newer types when it is not, and a result without separable parts fills
  line 1 with the short address and leaves the rest for the member
  (Consequences).
- **Android** fills in after the member types the address and taps
  **Find**, because the platform has no suggestions without a places
  service and a key. Results depend on the device's geocoding backend.
- **Web and desktop** use the workspace's map provider (ADR 0041 §12)
  only when the provider offers geocoding and the administrator turns
  address lookup on; otherwise the address is typed.

#### 4.1. The server's address lookup route

On the web, lookups go through a new first-party route under the
workspace, `GET .../maps/address-search` and `.../maps/address-details`,
with the same protections as ADR 0041 §12's map proxy: signed-in members
only, rate limits per member and workspace, operator-listed hosts only,
the check made on the resolved address, no redirects, the key added on
the server and never returned, and responses capped in size. The server
returns only the neutral result shape below, never the provider's raw
response. No provider script runs in the authenticated web origin.

#### 4.2. Native code stays thin

On the phone, a small native plugin in the device shell turns the
platform's results into one neutral shape (suggestions as display text,
and a result as address parts, coordinates and two signals: has a
sub-premise, is a business). It holds no business logic, names no object
and composes no messages; the shared guided-create code decides what to
fill in. Only the shell's own guided create calls it: it is not a
capability that plugins can declare or be granted.

#### 4.3. Turning it on, and what leaves

- **Off until an administrator turns it on**, per workspace and per
  platform (iPhone, Android, web), with `maps.settings.manage`
  (ADR 0041 §12). Each change is audited.
- **It is a purpose and the provider a processor** under ADR 0038:
  "Find addresses", with Apple, Google or the configured map provider
  named as processor. The settings page says what is sent and to whom.
- **Only what the member types in the address box is sent**, or their
  position for **Use where I am now**. Never names, telephone numbers,
  notes or any other field. Lookups start after three characters and a
  short pause, not on every key.
- **The step says where suggestions come from** ("Suggestions from Apple
  Maps"), and **Type it in myself** is always there.
- **Use where I am now** asks for location permission "While Using" only
  when the member taps it, and uses one position. Nothing is tracked or
  stored beyond the coordinates the member confirms (ADR 0041 §13).
- **Offline**, lookup is not offered and nothing is queued for later: the
  member types the address, and the property's coordinates stay empty
  until someone uses **Find on map** on the property.
- **Results are untrusted data.** They are shown as text, cut to each
  part's maximum length, coordinates checked to be in range, and
  country codes checked against ISO 3166. A result never fills a field
  the member cannot edit.

### 5. Matching, before anything new is made

- **People and accounts.** Before a new individual or business is made,
  the step searches by email, telephone (digits only) and name, and
  offers up to three matches ("Is this Ana Silva? Use her"). It uses the
  engine's search as the member, so it never reveals a record the member
  cannot read. Workspace matching rules are later (Open questions).
- **Properties.** Before a new property is made, the step looks for one
  with the same normalised line 1, postcode and country and the same
  line 2, or, when the result has coordinates, within 25 metres and the
  same line 2. A match is offered ("Flat 3B, Rua das Flores 12 already
  exists. Use it"). A match on line 1 without line 2 offers the building
  as the parent property instead. The search runs as the member.
- Matching suggests; the member decides. Choosing **Make a new one
  anyway** is allowed.

### 6. Creating

- **One composite, all or none** (ADR 0023): the records from create
  options, the relationships, the main record with its `sets`, and any
  optional record, with references between them. The usual audit,
  events, validation rules and automations apply, exactly as if the
  member had made each record by hand. If the composite fails, the step
  that owns the failing record opens with the error.
- **On a device** the composite runs on the replica with device-assigned
  ids (ADR 0031) and syncs with the queue. A conflict found on sync (for
  example a property created meanwhile by someone else) is shown as any
  sync conflict is.
- **Grants nothing.** Every step is checked as the member: a create option
  needs create access to each object it makes; fields the member cannot
  edit are not asked and fields they cannot read are not shown; lookups
  and searches return only what they can see; required fields and
  validation rules apply as on the record page. The manifest cannot set a
  value the member could not set themselves.

### 7. The manifest

```toml
[[guided_creates]]
name = "new_request"
label = "New request"
object = "request"

[[guided_creates.steps]]
name = "customer"
kind = "pick_or_create"
title = "Who is the customer?"
objects = ["platform.contacts:account", "platform.contacts:contact"]
create_options = ["new_individual", "new_business"]
sets = { account = "@customer.account", reported_by = "@customer.contact" }
fallback_fields = ["client_name", "client_phone"]

[[guided_creates.steps]]
name = "property"
kind = "place"
title = "Where is the work?"
object = "property"
address_field = "address"
relationship = { object = "property_contact", role_field = "roles", primary_field = "primary_contact" }
sets = { property = "@property.id" }
fallback_fields = ["address"]

[[guided_creates.steps]]
name = "work"
kind = "fields"
title = "What's needed?"
fields = ["name", "description", "preferred_dates", "source"]

[guided_creates.after]
quick_actions = ["book_assessment", "convert_to_job", "text_customer"]
```

The three quick actions after creation are ones Field Service declares
with this work (ADR 0032); it declares none today.

Create options are declared beside it (`[[guided_creates.create_options]]`)
with their records, asked fields and references. The manifest is checked
when it is read: unknown objects or fields, a `sets` naming a field of
the wrong type, a reference to a later step, or limits exceeded are
manifest errors. Labels and titles are translated like other manifest
labels (ADR 0042).

### 8. Contributions

Guided creates are served in the UI contributions with the apps, quick
actions and cards, only to members who may create the main object, with
steps and create options the member cannot use left out. A workspace
revision covers them, as it covers app cards.

### 9. Delivery slices

1. **The engine contract and the web wizard**: the manifest, checks,
   contributions, `pick_or_create`, `fields` and `review`, composite
   creation and drafts, on both stores and the device bridge.
2. **Field Service New request on the text fields** (fallbacks), usable
   before ADR 0045's objects are in service. Typed addresses only.
3. **iPhone address lookup**: the native plugin, the workspace setting,
   the `place` step's filling-in and matching.
4. **On the customer model**, once ADR 0045's objects are in service:
   the customer and property steps with their create options and
   relationships, and the End action that ends a relationship and offers
   to move open jobs (ADR 0045 §6).
5. **Android** lookup through `Geocoder`.
6. **Web and desktop** lookup through the server route, for providers
   that offer geocoding.
7. **Sales New opportunity** (account, contact, opportunity) on the same
   model.

## Alternatives considered

- **A Field Service screen.** Faster for one journey, but Sales needs the
  same shape, and a plugin-specific screen would sit outside the
  permission checks the generic one gets for free.
- **Administrator-built flows first** (Salesforce screen flows). The
  right end point, but a flow builder is a large tool; plugin-declared
  steps come first and can become the flows' first templates.
- **A paid address provider everywhere** (national address files, places
  APIs). Better suggestions on Android and the web, but a cost and a
  processor before any workspace asks for it. The platform providers
  cost nothing and need no key; a provider can be added on the web
  through the map provider setting.
- **Geocoding on the server for every address.** Would give every
  property coordinates, but sends every address to a third party whether
  or not the member wanted it. Lookup only when the member asks keeps
  the member in control of what leaves.

## Consequences

- One journey replaces four or five forms for the most common job of the
  day, and it makes the ADR 0045 model usable on a phone.
- The kernel gains a declarative, domain-neutral step model and a
  composite builder; plugins describe, they do not run code.
- Address lookup becomes a workspace choice with a named processor, which
  closes ADR 0041's geocoding question for lookups the member asks for.
  Automatic background geocoding stays out.
- The iPhone depends on Apple's deprecated placemark for separate
  postcode and street number. If Apple removes it before `MKAddress`
  offers the parts, the iPhone fills less and the member types more;
  nothing is lost.
- Android suggestions while typing need a places service and a key; this
  ADR does not add one.

## Open questions

- Which provider to recommend for web lookup, among those the map
  provider setting can hold, and whether it may also serve Android
  suggestions through the server route.
- Workspace matching rules for duplicates, or engine search only.
- Whether a workspace may turn steps off, reorder them or add fields,
  as the app layer allows for apps.
- Whether national postcode data (CTT in Portugal) should fill locality
  from a typed postcode offline.
