# 0046: Guided create

## Status

Built in part (proposed 2026-12-13): slices 1 and 2, with New job and New visit too
(#394, #457), address lookup on iPhone (#433), and offering people already there by
email, phone and name. Not built: the steps on ADR 0045's customer model, matching
rules, workspace changes, Portuguese address data, lookup elsewhere and Sales.
Finding an address step by step (§4.5, 2026-12-27) is built for Great Britain on
iPhone, and not yet checked on one.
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

Decided in review (2026-12-13):

- **Each platform uses its own maps provider:** Apple Maps on iPhone and
  Mac, Google on Android, Microsoft on Windows, and Google everywhere
  else (§4). Bing Maps, named in review for Windows, is retired for new
  customers, so Windows uses Azure Maps, its successor (proposed).
- **Duplicates follow matching rules** that administrators choose, and
  the member picks from what they find (§5).
- **Workspaces may reorder, turn off and add steps** (§9).
- **Portuguese address data is supported** (§4.5).
- What the providers' terms allow us to keep shapes what is stored
  (§4.4).
- **No server for now.** The first version is the one-person, offline
  one (ADR 0041), so every lookup runs on the device and nothing in this
  ADR needs a server until there is one. The server route (§4.1) and
  the platforms that need it (web, Windows, Android suggestions) wait
  for it.

Decided in review (2026-12-14):

- **Addresses are found postcode first**: postcode, then street, then
  house number, so each address needs as few lookups as possible;
  searching the whole address is the fallback (§4).
- **Lookups are blocked from bulk use**: started only by a member in the
  address step, paced, capped at 1,000 a member a day to start, and
  suggestions are never written (§4.4). The cap, pause and rate are
  configuration with workspace overrides up to a ceiling, never
  constants in code (§4.3).
- **An address the member accepts from a lookup is the workspace's own
  record**, with no legal review before slice 3; the provider's
  coordinates and unpicked suggestions are never kept (§4.4).
- **iOS is built first, with MapKit.** Other platforms' providers come
  with those platforms (slice 7); an open geocoder is not adopted now
  (Alternatives considered).

Decided (2026-12-21), interim: until ADR 0045's accounts and contacts
land, Field Service's customer step searches Contacts' people and
organisations (ADR 0035) and offers New person and New organisation,
setting a related-to Customer on the request; where they are not in
service it falls back as before. When ADR 0045's objects land it is
refactored to §3 and §7, and the stored Customer values move to the
request's Reported by and Account (docs/roadmap/README.md).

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
  a step picked or made (`account = "@{customer.account}"`).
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
   - Interim (2026-12-21): until Account and Contact exist, it searches
     Contacts' people and organisations, offers New person and New
     organisation, and sets the request's Customer, to be refactored to
     this design when they land (docs/roadmap/README.md).
   - Search by name, telephone or email; a contact result shows their
     account ("Ana Silva · Ana & João Silva").
   - **New individual**: first and last name, mobile, optional email.
     Makes a Consumer account, the contact with it as their Account, and
     their direct Account contact (ADR 0045 §5).
   - **Don't know their name** (in New individual): the member picks a
     role instead, and the property step makes the Property contact for
     that person alone, named by the role ("Occupant"), with no household
     account (ADR 0045 §5). The request's `account` stays empty until
     someone names them.
   - **New business**: business name, telephone, optional email, and the
     person to deal with, if any.
   - Duplicates are offered before anything new is made (§5).
   - Sets the request's `account` and `reported_by`.
2. **Where is the work?** (`place` over Property)
   - The account's current properties come first ("Flat 3B, Rua das
     Flores 12 · Tenant").
   - Otherwise the address lookup (§4), **Use where I am now**, or **Type
     it in myself**.
   - A new property asks how the customer relates to it (Homeowner, Owner,
     Tenant, Occupant, Managing agent) and makes the Property contact. If the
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

The `place` step fills in everything it can from as few lookups as
possible. It narrows down first and searches last:

1. **Postcode.** The member types the postcode, checked by its
   country's format as they type (Portugal: the código postal,
   `NNNN-NNN`). **It completes as they type**: from the first characters
   it suggests the postcodes that start with them, each with its
   locality and, in Portugal, its street ("1100-148 Lisboa · Rua das
   Flores"), narrowing with every character, so the member can tap
   one instead of typing the rest. The suggestions come from the
   national data on the device (§4.5) with no lookup, and the dash is
   added for them; without national data, suggestions come from the
   provider under the same pacing and cap (§4.4) once enough characters
   are typed to be useful (Portugal: the first four digits). Where national data is on the device (§4.5) it fills the
   locality and lists the postcode's streets with no lookup at all;
   otherwise one lookup turns the postcode into its locality and area.
2. **Street.** The member picks the street from the postcode's streets,
   or, without national data, types it and gets suggestions limited to
   the postcode's area. In Portugal a postcode usually covers one street
   or a stretch of one, so this is often a single choice.
3. **House number**, then floor or flat. The member types or picks the
   number, and one lookup confirms the whole address and places the pin.

So a typical address takes one to three lookups, not one per keystroke
across the whole country. **Search the whole address** stays available
for a member who does not know the postcode, with the same pacing and
cap (§4.4), and **Use where I am now** uses the phone's position (one
lookup).

**What is filled in from the result:**

| Filled in | From |
| --- | --- |
| Line 1 (street and number) | the result's street and number |
| Line 2 (floor, flat) | the result's sub-premise when the provider gives one; otherwise left for the member, with the cursor placed there |
| Locality, region, postcode, country | the result's parts; country stored as its ISO code |
| Latitude and longitude | shown from the result on the confirmation map; stored only from a source §4.4 allows |
| The property's name | line 1, and line 2 when present ("Rua das Flores 12, 3.º B") |
| The property's Type (ADR 0045 §2) | suggested, never assumed: Flat when there is a floor or flat, Commercial unit when the result is a business, otherwise none until the member picks |
| Parent property | offered when there is a floor or flat and a Building property at the same street address exists (§5), or **Also add the building** |
| An existing property | offered instead of a new one when one matches (§5) |
| The new individual's billing address | **Same as the property** ticked for a new Consumer account |

Every filled value is shown and editable on the step before the member
goes on; a small map shows the pin, which the member may drag (the
pin's coordinates follow; the address parts do not change). Nothing is saved
until the review is confirmed.

**Where the data comes from:**

| Where | Provider | Suggestions while typing | Turning a pick into parts and coordinates | Use where I am now | Key |
| --- | --- | --- | --- | --- | --- |
| iPhone | Apple Maps | MapKit `MKLocalSearchCompleter` (iOS 9.3) | `MKLocalSearch` (iOS 6.1); parts from the map item's placemark | `MKReverseGeocodingRequest` (iOS 26), else `CLGeocoder` | none |
| Mac (desktop app) | Apple Maps | MapKit `MKLocalSearchCompleter` (macOS 10.11.4) | `MKLocalSearch` | as on iPhone | none |
| Android | Google | Google Places autocomplete through the server route (§4.1); none from the platform alone | `Geocoder.getFromLocationName` with a listener (API 33), else the blocking call off the main thread; parts from `Address` (including `getPremises` and `getSubThoroughfare`) | `Geocoder.getFromLocation` | the server's, for suggestions |
| Windows (desktop app) | Microsoft (Azure Maps) | Azure Maps search through the server route | the same | Windows location, then the provider | the server's |
| Web, Linux and anything else | Google | Google Places autocomplete through the server route | Google Places details through the server route | the browser's location, then the provider | the server's |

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
- **The Mac** uses MapKit through the desktop shell's native side, as
  the iPhone does. **Windows, the web and other platforms** use the
  server route (§4.1) with the provider named above; the keys stay on
  the server. Without a configured provider, or with lookup turned off,
  the address is typed.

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
- **Its limits are settings, not code.** The daily cap per member, the
  pause before a lookup and the rate of lookups (§4.4) have platform
  defaults and ceilings in the platform configuration (`config/`,
  `address_lookup.*`), read at start-up, and each workspace's address
  lookup settings may lower them, or raise them up to the ceiling,
  audited like the rest. The values reach devices with the workspace's
  settings, as other workspace settings do, so a change needs neither a
  code change nor a new app release. Starting values: a cap of 1,000
  lookups a member a day (ceiling 2,000), a pause of 300 ms, and at most
  3 lookups a second. A value outside the ceiling is refused, and a
  missing or unreadable one falls back to the default. While there is no
  server, the device app carries the platform defaults in its own
  configuration and the workspace's settings live on the device, so an
  administrator's change applies at once; changing a default or a
  ceiling is a configuration change in the next app build, not code.
- **It is a purpose and the provider a processor** under ADR 0038:
  "Find addresses", with Apple, Google or the configured map provider
  named as processor. The settings page says what is sent and to whom.
- **Only what the member types in the address box is sent** (since
  2026-12-27 with a country: the note below), or their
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

Note (2026-12-21): **asked the first time.** Each platform's setting is
undecided until someone decides, and lookup stays off meanwhile. The
first holder of `maps.settings.manage` who reaches the place step on a
device that offers lookup is asked "Suggest addresses from Apple Maps?",
saying that only what is typed in the address box is sent to Apple;
**Turn on** or **Not now** saves on or off as the workspace's setting, so
no one is asked again. Members without the permission are not asked.
Settings → Address lookup can return a platform to undecided. The
workspace overrides of the limits come later.

Note (2026-12-21, later): **on by default, chosen in Settings.** This
replaces "Off until an administrator turns it on" above and the
first-time question. Address lookup is on by default for every
workspace, from each platform's own maps: Apple Maps on iPhone, and Google Maps
on Android when the Android app comes. Settings → Address lookup
says, per platform, where suggestions come from: the platform's maps,
marked as the default, or **Off**. Other providers join that list as
they are added. Holders of `maps.settings.manage` change it, audited as
before. Nothing is asked on the place step. An undecided platform reads
as the default, so a workspace that never opened the setting has lookup
on; a workspace that turned it off stays off. The settings page still
says what is sent and to whom, and the place step names the provider
beside its suggestions.

Note (2026-12-21): **the place step, as built.** On iPhone the place
step shows one **Find the address** box beside **Type in the address**.
The suggestions under it end with one small line naming where they come
from ("Suggestions from Apple Maps"). Picking a suggestion fills in the
address parts for the member to check; the coordinates are not filled
in, so the property's stay empty until **Find on map**. The web checks
the shell's answers again as untrusted text (each part cut to the
address field's limits, the country a two-letter code or left for the
member). Once today's lookups are used up the box says so in one line
and sends nothing more from that step.

Note (2026-12-21, later): **wherever an address is typed.** The box was
only on a place step, and Field Service's "Where is the work?" falls back
to the request's own Address while Contacts' properties are not in
service, so on iPhone it never showed. The **Find the address** box is now
part of the address input itself: on a step that asks an address field,
in the full form's New and Edit, and in quick actions. A found address
fills the parts in and keeps a second line the member typed. A place
step keeps its own box beside **Type in the address**, and the new
place's address input then leaves its box out, so there is only ever one.

Note (2026-12-27): **the country as a hint, and the house number after
the street** (iPhone only, Apple Maps only). The owner asked for a
drop-down of a street's addresses to pick from. Apple Maps cannot list
them, and the owner decided to use Apple Maps only for now, and agreed
that Apple is told which country to look in first.

What was measured with MapKit on a Mac (2026-12-26):

| Asked | Answer |
| --- | --- |
| "Rua Garrett 73", no region | no suggestion |
| the same, a region the size of Portugal | the right ones; the same for "Av. da Liberdade 210" and "Rua Dr. Eduardo Burnay 2" |
| "Rua Garrett 7" | number 7 only, never 70 or 73, in several towns |
| most suggestions for one text | 15 |
| a number that does not exist, 999, as a suggestion | usually none on that street |
| 999 looked up as an address, with a region near the street | answered as if it existed |
| the same without a region | the street, with no number |

So:

- **Suggestions go with a broad region.** The shell turns the country
  into a box as wide as the country, from a table of twelve, and
  Apple's adapter passes the numbers on. The boxes come from Natural
  Earth, which is in the public domain. The table and its rules are in the
  shell's `country_region.rs`. For any other country, such as Brazil,
  nothing is sent. Islands far from a country's main part, such as the
  Azores, Madeira and the Canary Islands, are outside its box: addresses
  there are found, but do not come first.
- **The country is the one of the time zone the workspace chose**, the
  setting phone numbers are read by. A chosen zone always comes first; one
  of no single country, such as UTC, sends none.
- **While none is chosen, it is the phone's Region**, the country picked in
  the iPhone's own Settings (owner's decision, 2026-12-27). That is a choice
  its owner made, and not where the phone is. The phone's position, time
  zone and language, and the country of its network or SIM, are never used:
  they follow the person who carries it. A phone with no Region sends
  nothing. The shell reads it when it is needed, takes only an ISO country
  code, and does not store it, sync it, or change the workspace's settings
  by it. The page cannot read or set it; it is told only whether a country
  is used. Another platform supplies its own through the same small source
  (`device_region.rs`), or none.
- **Only suggestions take it.** Looking up the picked address, and the
  map's positions (§4.4), never do, with any engine: an address is sent as
  it is, without a country Limiara knows from elsewhere. That is a privacy
  rule. With a region Apple Maps also answers the invented 999.
- **This changes "Only what the member types in the address box is
  sent"** above: the country's region now goes with it, and so does the
  suggestion the member taps, as before. Settings, the security page and
  the guide say so.
- **A street without a number is filled in and keeps the box open.**
  Whether it lacks one is read from the answer's parts, never from its
  text. The street, town and postcode go into the address at once, and each
  number typed changes the street line there, so **Next**, **Save**, a draft
  and the question on closing go by what is seen. The street stays
  with **Change**, and a **House number** box takes the focus. Each number
  typed is suggested as "Rua Garrett 73, Lisboa", or "10 Downing Street,
  London" where the number comes first, the picked street in the picked
  town on top. Picking one fills in the whole address. A floor and a flat
  typed after the number ("73 2.º Dto") go in their own parts, and only the
  number is looked up.
- **What the member types stays theirs.** An address found writes over a
  part only while it holds what the finder last put there, or what it held
  when the suggestion was tapped. Anything else is the member's. When that
  is the first line, the whole address stays as it is, so that two addresses
  are never mixed, and the box says so. Changing the number drops an address
  still being asked for, and starting the place again forgets its street.
  While the postcode is the one the maps gave for the street alone, the box
  says that it may differ by house number.
- **When the maps do not suggest the number**, the member can use it as
  typed. The postcode is then left empty: a street often has several, and
  the one the maps gave belongs to one stretch of it. When no country went
  with the question, the page does not say that the maps lack the number.
  **There is no
  number** uses the street alone. Neither asks the maps anything.
- **No more lookups than the typing asks for:** one for each pause in the
  number, one for a tapped address, and none for Change, which shows the
  list as it was. One the shell refused as too fast was never sent, and is
  asked again up to twice.
- **Addresses saved on the street** are listed below in guided create.
  They come from global search (ADR 0020) and each record is then read as
  the member, so sharing, field permissions and the workspace's bounds
  hold. No new route or index was needed. Nothing of them goes to Apple,
  and a saved map position is not copied. The search index leaves out a
  field with a read permission, so those addresses are not offered.

**The engine contract.** Lookup is built for more than one map provider,
called an engine, though Apple Maps is the only one now. One place in the
shell chooses the engine for the platform; no entry means no suggestions,
and addresses are typed. An engine says who it is and which company
receives what is typed, and answers neutral suggestions and places. The
page follows that and what the engine can do: whether it knows a street's
house numbers, and whether it needs a connection. It never asks which
engine it is. An engine may give a suggestion an id of its own, which comes
back as it was when the suggestion is picked and is never shown; Apple has
none. What holds only for Apple Maps stays in its adapter: the region, the
15 suggestions and the number said back as typed. An engine may take the
country instead, or nothing. A shared set of tests is run on every engine,
and Settings offer exactly the platforms that have one. How to add one is
in [the device docs](../api/device.md#adding-an-address-engine). Android,
Windows, Linux and the web get their engines later (§4, §10 slice 7).
Before another one is used:

- **Consent is per company.** The setting is kept per platform, which is
  the same thing only while each platform has one engine. A workspace that
  agreed to one company has not agreed to another. So before a platform
  gets its first engine from another company, gets a second one, or changes
  the one it has, the setting must record the company agreed to, and
  lookup stays off for the new one until an administrator agrees to it.
  This holds for a platform's first engine although lookup is on by
  default: a workspace that left the default on agreed to Apple only.
  A test lists the company agreed to for each platform, and fails when an
  engine of another one is registered.
- **Desktop apps need a place in the setting.** `ADDRESS_LOOKUP_PLATFORMS`
  is `ios`, `android` and `web`. Whether the Mac, Windows and Linux apps get
  names of their own or count as one of these is to be decided when they
  come. No stored setting changes now.

Rejected, or left for later:

- **MapKit's `addressFilter`.** With it, including addresses or postcodes
  found less, and leaving areas out changed nothing.
- **An official address list** (§4.5), which could show a street's numbers
  before anything is typed. Later, and not before the owner asks for it.
- **Looking up a range of numbers** to build a list. It is the bulk lookup
  §4.4 rules out, it would use up the day's lookups, and Apple Maps
  answers numbers that do not exist.
- **The country chosen on the address form.** It is the page's to say, and
  the shell should not take a region from the page.

#### 4.4. What the providers' terms allow us to keep

The providers' terms limit what may be stored from a lookup, and the
design must follow them. From the terms as read on 2026-12-13:

- **Apple** (Apple Developer Program License Agreement, Attachment 6):
  Map Data, which includes coordinates and any content provided through
  the service, may not be cached or stored except temporarily as needed
  to use the service, may not become part of a derived database, and an
  address result must be shown with the corresponding Apple map.
- **Google** (Maps Platform Service Specific Terms): coordinates from the
  Places API may be cached for at most 30 days; Google ids such as
  `place_id` may be kept; Geocoding API results may be kept longer only
  for the one end user who asked, never shared across users; and Google
  content may not be used with a non-Google map.
- **Microsoft** (Azure Maps): not yet checked.

So, with no server:

- **Lookups help the member fill in the form.** The confirmation map
  shows the result on the provider's own map (an Apple map on Apple
  platforms).
- **The property keeps the address; MapKit finds it again when needed.**
  Coordinates are needed only for the map, ordering a day's visits and
  the arrival prompt; Open in Maps and Directions work from the address
  text (ADR 0041 §3). The device geocodes a property's address with
  MapKit when one of these needs it, which costs nothing and needs no
  key, and keeps the result only in a device cache, as Apple's terms
  allow for using the service and for performance: for the properties of
  the coming days' visits, so the map works offline, and deleted when
  the visit is done or after 7 days (since 2026-12-25 at the end of the day
  of a visit that is done: the note below). The cache is encrypted with the
  replica and wiped with it (ADR 0024, ADR 0029).
- **Coordinates stored on the property come only from sources that are
  ours to keep:**
  - **the phone's own position**, when the member uses **Use where I am
    now** on site: a reading from Core Location, not Apple Maps data;
  - **a pin the member places or moves** themselves;
  - and when the member is on site, **Save this spot as a point** offers
    to keep the phone's position as a Property point (ADR 0045 §2) of the
    chosen type, such as the side gate, with its what3words if the
    customer gave one;
  - **national address data** whose licence allows storing it (§4.5).
- **When there is a server**, a geocoder licensed for stored results can
  give every confirmed address permanent coordinates; choosing one is an
  open question for then.
- **An address the member accepts and saves is the workspace's own
  record**, as a typed one is. An address is a fact the customer gave;
  the suggestion only saves typing it, and the member confirms and may
  edit every part. What would make a database of the provider's results
  is never done:
  - the provider's coordinates are never stored (above);
  - suggestions the member did not pick are never kept;
  - there are no bulk or background lookups, and results are never
    shared between workspaces or members beyond the record the member
    saved.
  Blocks enforce it rather than trust alone:
  - lookups start only from a member typing or tapping in a `place`
    step's address field, on screen; no API, automation, import or
    assistant request can run one;
  - suggestions are requested after a pause in typing, at most a few a
    second, and a member's lookups per day are capped (1,000 to start),
    after which the step falls back to typing the address;
  - the cap, the pause and the rate are settings, not code (§4.3);
  - suggestions live only in the open step's memory and are dropped
    when it closes; only the one the member saves is written.
  This is a judgement made in review without legal advice (2026-12-14);
  a lawyer may revisit it, and the rules above keep that cheap.
- **Google `place_id`** may be kept with an address to refresh it, where
  Google is the provider (later, with a server).

Note (2026-12-25): **the map's positions, as built** (iPhone only; the
answers of MapKit are not yet checked on an iPhone).

- **What starts a lookup.** Two of the rules above pull against each
  other: "geocodes when one of these needs it" and "only from a member
  typing or tapping". For positions this note replaces the second. A
  lookup starts from the member opening the map of a card, for the
  records it lists, or from the arrival prompt they turned on, for their
  own records of today, and from nothing else: no sync, timer, API,
  automation, import or assistant. Nothing is looked up ahead of the day
  the member looks at.
- **Why it stays within the terms as read above.** Each lookup serves
  what the member is using, on the provider's own map, and its answer is
  kept only for as long as that use. Lookups run one at a time, only with
  the app in front and the workspace open, for at most 20 waiting
  addresses, through the same pause, rate and daily cap as the search.
- **It needs a yes of its own.** The search is on by default (§4.3), since
  there the member types what is sent. Here saved addresses are sent
  without anyone typing them, so nothing is sent until a holder of
  `maps.settings.manage` has turned that on for the iPhone, as **Map
  positions**. It is a separate decision, `saved_ios` in the
  `address_lookup` setting, and not a yes to the search read more widely:
  the first-time question of 2026-12-21 and the API stored `true` for "what
  is typed in the address box", and nobody who answered that was told of
  saved addresses. The other way, setting every stored yes back to
  undecided once, was not taken: it would lose real answers, and a later
  yes to the search would again be taken for more than it said. Turning
  lookup off for the iPhone turns both off.
  - **Where it is asked.** Settings → Address lookup has two choices for the
    iPhone, **Suggestions** and **Map positions**, the second off until it
    is turned on. Until then the map says so and, in a local workspace,
    offers **Turn on map positions**, which turns lookup on too where it was
    off. A synced device cannot change the workspace's settings, so there it
    says that someone who manages them can, in a browser.
  - **What is said before the yes**, and again where a member turns the
    arrival prompt on: that the saved addresses on the schedule, today's and
    later ones, go to Apple, and that the arrival prompt sends them without
    the map being opened.
- **What is sent** is the street (or the building's name), postcode,
  town, region and country of an address the engine lets the member read:
  never the unit, floor, second line, reference or a name. An address with
  neither a street nor a postcode that names one is not sent, since no
  answer to it could be accepted. Coordinates
  saved on the address always win and nothing is sent.
- **Which address.** The one the record's card shows (ADR 0041 §8): a
  visit's own or, only while that is empty and the member may read that it
  is, its job's. The position is kept under that address's path. Before the
  text is sent, before the answer is kept and whenever what is kept is gone
  through, the record is read again by the same rule, so a position kept for
  the job's address goes when the visit gets its own, when either is hidden
  from the member, or when the job moves.
- **What is kept** is a table of the device's own in the workspace's
  encrypted file, not an engine migration: the record, a digest of the
  text looked up, the position and when it was found. It is no record
  data: it is in no sync, export, backup, history, log or API answer, and
  the page is told only that a record has a pin.
- **When it goes:** after 7 days, or a clock set back; when the record is
  moved out of the coming 7 days, deleted or no longer readable; when its
  address changes; when lookup is turned off; on sign-out, a wipe, removing
  the workspace and closing a local one. Quitting the app keeps it. A close
  does not wait for another write to the file, so what it could not delete
  at once goes by its age. An app that does not run cannot delete: what
  expired meanwhile is deleted when the workspace next opens, before it is
  used.
- **A finished visit keeps its position until its day ends** (amended
  2026-12-25). The text above said "deleted when the visit is done". The
  owner decided on 2026-12-24 that finished visits stay on today's map, in
  grey, so the map still needs the position that day, and deleting it would
  take the pin away as the work is done. The day is the one the map counts:
  that of the visit's start, in the workspace's time zone. After it the
  position is no longer used, and it is deleted within the hour while the
  app runs. The 7 days and every other reason above still hold. A finished
  visit is never looked up anew: one without a position by then is listed
  without a pin, and one finished on another day than its own loses its
  position at once.
- **A poor match is refused.** The country must agree, the street when the
  address has one, and the town or the postcode. The same street name is in
  the next village too, so the beginning of a postcode (`2560` of
  `2560-496`) is not enough where the towns differ: that answer is refused.
  Streets agree word by word. Only a fixed list of abbreviations is known,
  and a joining word counts where nothing else tells the street apart
  (`Rua A`). "Not found" is remembered for 24 hours.
- **Precise** is the address's own house number on its own street, where the
  town agrees or the whole postcode does and is one of a street or so
  (seven digits, or five characters with letters). A floor or a number after
  the house number is none. Anything less is shown and called approximate,
  in the list and to VoiceOver.
- **The arrival prompt watches precise positions only.** A street may be
  longer than its circle, so an approximate one would ask at the wrong
  place. An address without a house number gets the prompt once a number,
  a pin or the phone's own position is saved.
- **The route to an address rests on Map positions too** (ADR 0041 §10, "On
  the way"; decided by the product owner on 2026-12-25), also when the
  address has coordinates of its own. It sends Apple where the phone is as
  well, so the setting and the map say so, and each member is asked once
  on their own phone before the first route: a workspace that turned Map
  positions on before is covered by that question. Without both, no route
  is asked for. The yes to the search counts for neither.
- **A failed lookup** waits 30 seconds, then 2, 10 and 30 minutes. Without
  a connection, when Apple Maps holds requests back, or when it does not
  answer within 10 seconds, the next address would fare no better: all of
  them wait together, and one is tried. What was never sent does not count
  towards the daily cap, which the search shares. Once the cap is reached,
  they wait an hour. The member's **Try again** and the phone coming back
  online try at once; coming back to the app does not.

#### 4.5. National address data, Portugal first

Countries publish postcode and address data that is often better than a
global provider's and may be licensed for storage. The platform supports
it per country, starting with Portugal:

- **Postcodes are checked by their country's format** (Portugal
  `NNNN-NNN`) as the member types, with or without lookup turned on.
- **A known postcode fills in its locality and region**, and for
  Portugal the street names of that postcode, offline from data the
  device carries for the workspace's countries. This is the first step
  of the address (§4), so in Portugal most addresses need a lookup only
  to confirm the house number.
- **The data's licence must allow the use**: CTT's postcode database is
  licensed, and open alternatives exist with their own terms. The source
  is chosen by the operator, recorded with its licence, and updated with
  the app's data releases. It carries no personal data.

Note (2026-12-27): **finding an address step by step, Great Britain first.** The
owner approved the screens: type a town, pick the area, pick the street, type
the number, or start from the postcode. Portugal follows when its statistics
office's site is back. Built on the device: the data's file, its reader and the
program that builds it (`crates/place-pack`, `crates/place-pack-gb`), the shell's
part (`place_lists.rs`) and the steps in the address box. What is not built says so.

Decided by the owner (2026-12-27):

- **The list goes inside the app.**
- **The files are not in this repository or attached to it.** The built file and
  the survey's original belong in a private store the owner keeps. This
  repository has the credits, the digests and the builder.
- **The maps do everything the list does not.** A town the list knows is not sent
  to Apple. A street or postcode typed first, a number's postcode, and a name an
  area or street step does not have ("Northern Quarter" in Manchester) are asked
  of the maps, on Apple devices MapKit.

**A second kind of source.** Apple Maps cannot list a town's areas or an area's
streets: asked for one letter in a small region, it answers with countries. So
the engine contract (§4.3) gets a second trait beside `AddressSource`, for a
source that lists places:

- **It says who it is and which steps it has**, in order, from a closed set:
  town, area, street, and for a list that has them number and postcode. A row
  may bring its own full postcode, and a number or a street that has several leads to
  the postcode step, where the member picks. A list without numbers has the first three
  and answers as before. The page draws the steps it is told of
  and never asks which source or country it is.
- **It answers one question:** the rows of a step, under the row picked before
  it, that fit the text typed, one page at a time, with how many there are. A
  row is a title, a line under it, an id of the source's own and the step it
  leads to. An id holds the data's version, so one from older data is refused
  and the member picks again.
- **One place chooses it**, by country. The country is the one §4.3 already works
  out for the hint; the device's Region is read for it only in an app that has lists.
  No entry means no steps: the box works as it does today.
- **It may be anywhere.** The shell reads a file on the device. iOS and Android
  share the code, and only the iPhone's release build carries a list so far. Not
  built: desktops, and the web, which would ask the server (§4.1) for the same file. A source that asks a company over the network says
  so and needs the consent of §4.3; one that reads a file has no company, needs
  none, and is not paced, capped or counted.
- **Its shared tests** are those of the engines where they apply: rows are inert
  text within limits, errors have stable codes, and nothing typed is kept.

**How the steps and the maps share the work.**

| Step | Answered by | What leaves the phone |
| --- | --- | --- |
| Town, area, street | the list on the phone | nothing |
| Number typed | Apple Maps, for the postcode only | "84 Heaton Moor Road, Stockport", as in §4.3; with "SK4" too where the town has two streets of that name, and with where the town is when the list has another of its name |
| Area or street the list does not have | Apple Maps, when **Search the maps** is tapped | the text and the town picked, with where it is when the list has another of its name |
| Postcode typed first | Apple Maps | the postcode, as today |
| Street or anything else typed first | Apple Maps | the text, as today |

- **In the first box the list answers first.** While it finds a town for the
  text, or cannot be read, the maps are not asked, and a last row, **Search the maps for "…"**,
  asks them when it is tapped. When the list finds none, as for a postcode, most
  streets and any place it does not cover, the maps are asked at once, as today.
  Asking both at once would send every town's name to Apple.
- **In the area and street steps** nothing is sent as the member types. When the
  list has nothing for the text, **Search the maps for "…" in** the town asks them. A
  street picked there goes on to its number; a town goes on in the list.
- **The street is the list's and the number is the member's.** Apple Maps finds
  number 999 on every street, so a found number proves nothing: the page says to
  check it with the customer, and **There is no number** stays. From the maps'
  answer only the postcode is taken, and only when the number and the street are
  the same as picked and the postcode starts with the code the list has for that
  street ("SK4"). Numbers are compared as numbers since 2026-12-27: until then an
  answer for number 24 was taken for "2-4". Otherwise it is left empty, and the page says to add it. In
  3,149 cases a town has one street name twice in one postcode district: two
  streets, or one long road through two areas. The source puts over 500 m between
  about a third of them. The list cannot say which, so there the maps are not
  asked, the postcode is left empty and the page says to ask the customer for it. The question
  goes through the pause, rate and cap
  of §4.3.
- **A postcode goes straight to its street.** The maps' answer names the street,
  and the member lands on the number. The list cannot do this: OS Open Names
  gives a postcode a point and no street, and the nearest road is a guess (SK4
  4HY gives Moor Top Place and is Heaton Moor Road). One whose answer has no
  street fills in the town and the postcode, and the street is picked from the
  list: the postcode stays for a street of its district and is dropped for others.
  Only the postcode the member tapped counts. The maps also give one for a town or
  a quarter, that of its middle, and it is not used.
- **A town the maps name goes on in the list** only when the maps say it is in the
  list's own country and the list has exactly one of that name. With several, such as Newport, or when the list could not be read to
  its end, the member picks which from their rows.
- **With the maps off, or no signal,** the listed steps still work and the
  postcode is typed. The setting is the maps' alone, and Settings say what the list
  keeps from being sent.

**What a town is.**

- **In a metropolitan county** a city's name brings the city first, then the
  boroughs around it, the ones with the most streets first: Manchester, then
  Wigan, Bolton, Stockport. A borough is one town with everything in it, as
  people say "Stockport" for all of it, and a borough and the town it is named
  after are one row. The source leaves these counties out, so the builder has
  the 36 boroughs in a table. London is the same: London first, meaning all 33
  boroughs, then each.
- **A plain town** (Shrewsbury) has the suburbs the source has for it. One with
  a single area, as most villages have, goes straight to its streets.
- **Towns inside a borough, and suburbs, are found by their own names too**
  ("Altrincham", "Brixton"), with where they are on the line under them.
- **A town with names in two languages** is found by both and shows both, the
  English one first: Swansea, with Abertawe beside it.
- **The best match comes first:** the whole name, then names that start with the
  text or have it as a word of a larger place's own name, by size. So "Hull" gives
  Kingston upon Hull before Hull Bridge, with no rule for Hull.

**Areas are a guess, towns are not.** The source names a road's town and never
its suburb. A suburb belongs to the town most roads around it name, and a street
goes to the nearest area of its own town. Edges are therefore wrong by a street
or so, and:

- **All of the town** is always the first row of the areas, and **Not here?
  Search all of the town** always follows the streets of an area. Both list
  every street of the town, whatever its area.
- **Streets that name no town** (69,974 of 985,551, mostly country roads) are
  listed under the nearest place of their district, marked as outside it.
- **Same names stay apart.** Stockport has seven Station Roads: each row of a
  whole town shows its area, and two in one area show their postcode district.
  Two areas or towns of one name show their district, then the postcode
  district, whichever page of rows they are on. Where a town is stays with it once
  picked: in the steps, in what the maps are asked and as the address's region.
- **A road keeps the town the data names for it,** also on the edge of another
  borough (1,370 roads), and is listed under
  both, also where the town is itself a borough or London. 96 rows for
  towns still look like another one, small places some kilometres apart; the name
  of the nearest town would tell them apart (roadmap).
- **Not covered:** Northern Ireland, the Isle of Man and the Channel Islands.
  The file says so, and an address there is searched or typed as today.

**The file.** One read-only file for a country, of our own simple format: sorted
names once each, then tables of numbers. SQLite was measured with the same data:
27.9 MB against 14.5 MB on the phone, and 10.9 MB against 5.5 MB compressed. It
would also run a database engine over a file we treat as untrusted, and its
bytes change with the library's version. The reader checks everything when it
opens the file and answers typed errors. It knows no country: what a town is and
how streets are grouped is in the builder. Coordinates are used to group streets
and are not in the file.

**Where the file lives: in the app** (decided 2026-12-27).

| | In the app | Downloaded on first use | A pack of its own |
| --- | --- | --- | --- |
| Works without signal | from the start | only after the download | only after it is chosen |
| Size | about 5.5 MB in every app | none until used | none until chosen |
| Needs a server of ours | no | yes, and it learns who asks | yes |
| Integrity | the app's own signature, and SHA-256 | a signature and key of our own | the same |
| Update | with the app | at any time | at any time |

There is no server yet, the first visit to a cellar must work, and street names
change slowly. When the files of all countries pass 30 MB together, countries
other than the workspace's move to a download; the format and the contract stay
as they are.

- **Building it.** `unzip -p opname_csv_gb.zip 'Data/*.csv' | place-pack-gb
  2026-10 gb.places`. The same source gives the same bytes, in whatever order
  its files come.
- **Not in git.** The repository holds a small text entry per country: the
  source's name, release, size and digest, and the file's SHA-256
  (`apps/device-shell/src-tauri/place-lists.json`). The file and the source it was
  made from belong in the private store, the source because the survey's download
  address names no release and will serve the next one.
- **Into an app.** A build takes the files from the folder `TAURI_PLACE_LISTS`
  names, checks size and SHA-256, and fails when they differ. Without it, as in a
  public checkout, a fork and continuous integration, it builds an app with no lists
  and the address box works as before. The TestFlight workflow fetches them when its
  environment has the store's credential, checks that they are in the finished app,
  and says in its summary when they are not
  ([runbook](../operations/testflight.md#place-lists)). They are compressed in the
  app, so it grows by about 5.5 MB; opened, a list takes 14.5 MB of memory.
- **When it is opened** the app checks the same SHA-256, compiled in. If it is
  wrong, the steps are not offered and the box works as today.
- **Updating.** OS Open Names has a release every three months. A person builds
  the new one, looks at the program's counts, and changes the entry. Saved
  addresses are text of their own and do not change.
- **The licence** is the Open Government Licence v3.0, which allows storing and
  passing on. The lists say "Places: Ordnance Survey", and Settings → Address
  lookup, on a device whose app has a list, shows the file's own statements. The app
  has no other page of notices:

  > Contains OS data © Crown copyright and database rights 2026.
  > Contains Royal Mail data © Royal Mail copyright and database right 2026.
  > Contains National Statistics data © Crown copyright and database right 2026.

**Considered and left out:** postcodes in the file, which add about 12 MB for a
guess; listing a street's numbers by asking the maps for many points, which is
the bulk lookup §4.4 rules out; and one trait for both kinds of source, since a
map cannot list and a list cannot search a text.

Note (2026-12-27): **Portugal, with door numbers and postcodes.** The owner approved
the screens and decided:

- **It is built now and goes into no app yet.** The statistics office's site has been
  down, and what we hold is a volunteer's copy of its list. A list ships only when it is
  built from the office's own files. If the site stays down, the owner is asked again
  about the copy.
- **All door numbers are in it, as suggestions.**
- **Street names are the source's.** A missing word is never guessed.

Built: the format's second version and its reader (`crates/place-pack`), and the builder
(`crates/place-pack-pt`), with its comparison of the two sources, and the number and
postcode steps in the contract, the shell and the page, tried in a browser with the list
built from the copy. No code of the shell or the page names the country: they go by the
steps a list has, and by whether it says that its areas are parishes.

**The steps.** Município, freguesia, rua, número. A town is a municipality (308), and an
area is a parish. Each parish is also found in the first box, with its municipality under
it ("Estoril", in Cascais). A municipality with one area goes straight to its streets.

The town on the address is the municipality. The source's own postal locality is often a
village in it, and is only a name the area is found by. Two pairs of municipalities share a
name (Lagoa and Calheta), and each street of theirs says its district or island, which becomes the
region of the address. A town whose name is the only one leaves the region empty, as in Great
Britain.

**Merged parishes.** Many parishes were merged in 2013, and people still use the old
names. A merged one is split into the old ones where the source's own postal localities
tell them apart: at least two localities, each with 20 addresses and 2% of the parish,
and each made of words of its official name. 493 of 634 are split; the others stay
whole. An area is found by its short name, its official name, the old names in it and the
localities its addresses are written with, and shows the short one, with the name it was
found by under it ("Found as …").

**Names, read and never completed.** The source writes capitals, short forms and few small
words: "R FLORES".

- A short form is written out only when it has one meaning ("R" is Rua). One that may mean
  several things stays.
- An accent is put back only where the official names of places have it, or where the
  source's other records do and nearly all agree.
- "Rua Flores" stays without its "das". Where one record of the street has the small word,
  that spelling is shown.
- Several spellings of one street in one area are one row.
- The search passes over de, da, do, das, dos and e, and takes Dr. and Doutor, S. and São,
  and 1º and 1 as the same. Those words are in the file, so the reader still knows no
  language. "Gaia" finds Vila Nova de Gaia by the rule that finds Hull.

**Residents' names are left out.** The source's street field sometimes holds a house's
name, or a family's. A name that says no kind of way or place is not listed, nor one with
"família" or "herdeiros", nor a farm with a person's name and only an address or two: a title
(Dona, Senhor, Dr.) or a common first name anywhere in it, unless it is a saint's. One way of
writing a street that says so hides it under all, and what is not sure is hidden. What
follows a street's name and names the house is cut. The rule hides 3,700 names in the copy, with
9,030 addresses. It is a rule about words and cannot
be complete, since a surname alone looks like any other word: before a list ships, a person
reads through the rarest names. The address itself stays in the file only as a postcode of its area.

**Numbers are suggestions.** The list is of homes, and few workplaces are in it, so a number
that is missing proves nothing: the member may type any. It shows digits with up to two letters.
"Lote 3", kilometres and ranges are typed. **Flats are typed only:** the source has floors
and units, and the file does not.

**Where the postcode comes from.**

| What the member has | Postcode |
| --- | --- |
| A number that is listed | the number's own |
| A number with two postcodes, on this street or on one of its name in another area of the town | one row that says so and leads to its postcodes, for the member to pick (one row in ten in the copy) |
| A number that is not listed, or none, on a street with one postcode and the only one of its name in the town | the street's, and the page says to check it |
| A number that is not listed, or none, on any other street | the member picks from the street's postcodes, or leaves it empty. The maps are asked too when a number is typed, unless two streets there cannot be told apart, and only one of the street's own postcodes is taken from them |
| No street | one of the postcodes of the area's addresses without a street, or typed |

- **No street** is a choice under the streets, since many country addresses have none. The member then
  types the place or the house's name. At first eight streets are shown, so that the choice
  is in sight.
- **An address with no street keeps its parish** on the second address line (the owner decided,
  2026-12-27), since the municipality alone says little of where a house in the country is:
  "Casa da Eira", "Estoril", then the postcode and "Cascais".
  - It is the short name that the list shows, not the official or old one it was found by.
  - A second line the member typed is never written over, and one they emptied stays empty
    until they pick another place.
  - It is left out where it has the name of the town, or of what is typed on the first line.
  - A postcode of another parish than the one picked leaves it out. Where no parish was
    picked, it is that of the postcode.
  - Another address found takes it away. A guided create remembers which line is its own from
    step to step and in its draft; a draft from before that opens as it did, and its line counts
    as the member's.
  - In a saved record, nothing tells our line from the member's, so it stays. When a found address
    is in another town and the second line stays, in any country, the page says so and asks the
    member to check it.
  - Directions send it between the house and the town, and leave it out when the address
    is too long for a maps app. The map position is looked up without it, as without
    any second line.
- **None of several is picked for the member**, and the postcode can always be left empty.
- **The names of streets on the maps** are compared without joining words for a list with
  numbers, so that "Rua de São Bento" on the maps is the list's "Rua São Bento". In the same way
  "Rua Flores" and "Rua das Flores" in two areas of a town count as one name, and neither has a sure postcode.
- **A number is compared as a number.** "12-A" is "12 A", and "2-4" is never 24.
- **The maps are asked** for the whole address when the list cannot give its postcode, for a street,
  area or place the list does not have ("Chiado"), and for a postcode typed first, always
  as the table for Great Britain says. The confirmation map, positions and directions stay
  MapKit's on Apple devices.

**The maps' spelling of a street is not offered.** The owner asked for it where the terms allow:
"Rua das Flores" from Apple for the list's "Rua Flores". The terms as recorded in §4.4
allow a member to accept an address the maps suggest, shown with its Apple map. They
do not clearly allow taking a word from Apple to correct a row of our list, shown beside that
list, and a list corrected that way over time would be a derived database. Asking for it would
also send an address that the list has already answered. So it is left out until somebody
qualified has read the terms. A member who searches the maps gets Apple's own address, as
today, and may always edit the street.

**The sources.** The addresses are the Base Nacional de Moradas of Instituto Nacional de Estatística (INE).
They do not say their municipality or parish, so each is placed by its position in the
parish limits of Direção-Geral do Território (DGT), the CAOP 2025. Both are published on
dados.gov.pt under CC BY 4.0, which allows storing, changing and passing on with credit.

- **The office's own files** are GML, one for each municipality, in the INSPIRE schema for
  addresses. The program reads them by the schema and has only been tried on made-up ones.
  It refuses a file that is not as the schema says rather than guess.
- **The check before shipping.** `place-pack-pt compare OFFICE COPY` pairs the addresses of the
  two by place and words, and counts what differs in each field. The list
  is built from the office's files whatever it says; it tells whether what was tried on the
  copy still holds. The two agreed on every street, number, floor, unit, postcode and place for the
  44,931 addresses of a council that publishes its part of the office's list. The locality did not: that
  table has the municipality there. If the office's files do too, merged parishes stay whole
  until another source tells them apart.
- **Addresses the office could not place** (520 in the copy) stand together at seven points,
  whatever town they name. They are left out: their parish would be wrong.
- **Addresses that name another municipality** than the one they stand in (445 in the copy) are left out
  and counted, so no street is given a town that its source does not say.
- **The limits** are GeoPackage files, which are SQLite databases. One query, made with
  SQLite's own program, turns them into rows of text that the builder reads, so no database
  engine becomes a dependency of the build.
- **No new library.** The GML is read with `quick-xml`, which was already in the lock file.

**The credits.** The page says "Places: INE · DGT" under each list. The file's statements name both offices
and their data, link the licence, say what we changed (addresses placed in parishes,
abbreviations written out, accents restored, spellings joined, records left out), and say
that neither office endorses it. They are in Portuguese and in English. The wording is
ours and has had no legal advice.

**The file.** Version 2 adds to the tables of version 1: how a postcode is written, words read
alike, what areas are called, official and other names of areas, and, for each area, its postcodes and door numbers
as small differences in as few bytes as they need. A list with none of that is still
written as version 1, to the byte, so Great Britain's file and digest do not change, and both
versions are read. Every number is read once when the file opens, so a damaged file is one
error then and never one later.

| Measured on the copy | Portugal | With Great Britain |
| --- | --- | --- |
| Opened, in memory | 11.0 MB | 25.5 MB |
| In the app, compressed | 4.6 MB | 10.1 MB of 30 |

It has 365,507 streets in 3,872 areas and 2,430,304 door numbers. On a desktop computer it
opens in 71 ms, a search for a town takes 11 ms, one for a street in all of Lisbon 5 ms
and a street's numbers up to 8 ms, since they are compared with every street of its name in the town. Nothing is measured on an iPhone yet.

- **Building it.**

  ```text
  sqlite3 -readonly -csv FILE.gpkg "select dtmnfr, freguesia, designacao_simplificada,
    municipio, distrito_ilha, hex(geom) from TABLE_freguesias" >> limits.csv
  place-pack-pt build 2026-10 limits.csv FOLDER_OF_GML pt.places
  ```

- **What is kept in the private store:** the built file, the office's files and the limits. This
  repository has the credits, the digests and the builder, and its tests use made-up places.

### 5. Matching, before anything new is made

- **Matching rules decide what counts as a possible duplicate**, as
  Salesforce's matching and duplicate rules do. A rule names an object,
  the fields to compare and how (exact, normalised, telephone digits,
  email, name similarity, address and distance), and what happens on a
  match: **offer** the matches, or **ask for a reason** before making a
  new one anyway. Plugins ship starting rules; administrators with
  `objects.manage` (or the object's `customise`) choose which rules are
  active and add their own. Rules are domain-neutral engine metadata.
- **The member picks.** Matches are offered with enough to tell them
  apart ("Ana Silva · Ana & João Silva · 912 345 678"), and the member
  uses one or makes a new record.
- **People and accounts.** Contacts ships rules on email, telephone
  (digits only) and name, offering up to three matches ("Is this Ana
  Silva? Use her"). Matching runs as the member, so it never reveals a
  record the member cannot read.
- **Properties.** Before a new property is made, the step looks for one
  with the same normalised line 1, postcode and country and the same
  line 2, or, when both have coordinates (the property's own or from the device cache), within 25 metres and the
  same line 2. A match is offered ("Flat 3B, Rua das Flores 12 already
  exists. Use it"). A match on line 1 without line 2 offers the building
  as the parent property instead. The search runs as the member.
- Matching suggests; the member decides. **Make a new one anyway** is
  always possible, with a reason when the rule asks for one, recorded in
  the new record's history.

### 6. Creating

- **One composite, all or none** (ADR 0023): the records from create
  options, the relationships, the main record with its `sets`, and any
  optional record, with references between them. An optional record of
  the plugin's own object that names a `main_field`, a lookup to the
  record being made (a job's first visit), is made after it and points
  at it (decided 2026-12-21); no step's `sets` may read it. The usual audit,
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
sets = { account = "@{customer.account}", reported_by = "@{customer.contact}" }
fallback_fields = ["client_name", "client_phone"]

[[guided_creates.steps]]
name = "property"
kind = "place"
title = "Where is the work?"
object = "platform.contacts:property"
address_field = "address"
relationship = { object = "platform.contacts:property_contact", role_field = "roles", primary_field = "primary_contact" }
sets = { property = "@{property.id}" }
fallback_fields = ["address"]

[[guided_creates.steps]]
name = "work"
kind = "fields"
title = "What's needed?"
fields = ["name", "description", "preferred_date", "preferred_time", "source"]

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

### 9. Workspace changes

Administrators with `objects.manage`, or `customise` on the main object,
may change a plugin's guided create for their workspace, in a layer over
the shipped one, as apps are (ADR 0041 §19):

- **Reorder** steps (the review stays last).
- **Turn off** a step. A step that sets a required field cannot be
  turned off unless its fields are asked in another step.
- **Add** steps of the same kinds: a `fields` step with fields of the
  main object, or a `pick_or_create` step for one of its lookups, with
  create options limited to the target's fields.
- **Relabel** steps and create options, in each language.
- **Reset to shipped** restores the plugin's version. A plugin upgrade
  updates shipped steps the workspace has not changed, and lists the
  ones it has, as the app layer does.

Workspace changes are metadata, audited and versioned with the
workspace's other metadata, and they cannot widen anything: every step
still runs as the member (§6).

### 10. Delivery slices

1. **The engine contract and the web wizard**: the manifest, checks,
   contributions, `pick_or_create`, `fields` and `review`, composite
   creation and drafts, on both stores and the device bridge.
2. **Field Service New request on the text fields** (fallbacks), usable
   before ADR 0045's objects are in service. Typed addresses only.
3. **iPhone address lookup**: the native plugin, the workspace setting,
   the `place` step's filling-in and matching, the device's coordinate
   cache, and stored coordinates from the phone's position or the
   member's pin (§4.4).
4. **On the customer model**, once ADR 0045's objects are in service:
   the customer and property steps with their create options and
   relationships, and the End action that ends a relationship and offers
   to move open jobs (ADR 0045 §6).
5. **Matching rules** (§5) and **workspace changes** (§9).
6. **Portuguese address data** (§4.5).
7. **Mac** through MapKit and **Android** through `Geocoder`, on the
   device; then, once there is a server, the server route for Android
   suggestions, **web and Windows**.
8. **Sales New opportunity** (account, contact, opportunity) on the same
   model.

## Alternatives considered

- **An open geocoder now** (OpenStreetMap data through Photon or
  Nominatim, an address index for Portugal on the device, or a paid
  service built on open data). Results could be stored with
  attribution, but the public Photon and Nominatim servers are not for
  search-as-you-type from apps, an index on the device needs Portuguese
  coverage measured first, and a paid service puts an API key in the
  app. Decided in review (2026-12-14): MapKit for now; an open geocoder
  is the first candidate once there is a server (Open questions).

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

- **A geocoder licensed for stored results**, once there is a server
  (§4.4): an open geocoder on OpenStreetMap data, run by us, is the first
  candidate (Alternatives considered).
- **Azure Maps' terms** on storing results, before Windows uses it.
- **The Portuguese address data source** and its licence (§4.5).
