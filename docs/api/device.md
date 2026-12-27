# Device API

**Status:** experimental routes served by the app on a device

The app on a phone or desktop answers the [Objects API](objects.md) through
its own command bridge, for a workspace that lives only on the device and
for a synced one. This page covers what the device adds to that API: which
routes a local workspace serves, and the routes that reach the device's own
features (address lookup, Contacts and speech). Syncing, pinned records,
held conflicts and drafts are part of the [Objects API](objects.md).

## Local workspaces on a device

A local workspace lives only on the device, with no server or account
([ADR 0024](../adr/0024-limiara-on-device.md), "Standalone workspaces"). The
device's command bridge answers the same routes, in the same shapes, for its
owner, who holds an owner's permissions. `GET /api/v1/workspaces` and the UI
contributions report `"mode": "local"` (a synced workspace reports
`"replica"`), and the contributions leave out `reports.manage`.

The first slice serves only these routes, reads included; every other
request answers `403 local.unavailable`:

- `/me`, `/workspaces`, the UI contributions, `users` and `roles` (the owner
  and the one Owner role);
- objects: list, create, read, change and delete; fields: create, change,
  delete and lookup candidates; validation rules: list, create, change and
  delete;
- quick actions: list, create, change, delete and run, and the messages they
  prepare;
- records: list, create, read, change, delete, undelete, archive and
  unarchive, with their related lists, timeline, history and activity;
- the draft settings, since the workspace keeps its own drafts;
- composite requests, which create, change and delete several records all
  or none, as the guided create wizard does (ADR 0046);
- `search` and `query`;
- the workspace's [one recycle bin](recycle-bin.md#the-workspaces-one-recycle-bin),
  with deleting for good and emptying it, and when its
  [recycle bins](#emptying-the-recycle-bins) start being emptied.

Automations, object and field permissions, sharing, owner changes, reports,
bulk jobs, the assistant policy and the change log are not served, and the web
shell offers none of them there. What is served answers as a server does: the
owner's permissions, the field rules and which plugins are on decide.

The app's controller creates, lists, opens, closes and deletes local
workspaces. This is not part of the server's HTTP API: the app shell serves
it to its own web view only, under `/api/device/local`:

- `GET /api/device/local` lists them, `{"workspaces": [{"id", "name",
  "owner_name", "created_at", "opened_at", "last_backup_at",
  "last_backup_earlier_key"}], "can_delete", "can_export", "unavailable"}`:
  `last_backup_at` is when the last backup the device knows of was made,
  automatic or saved from the export sheet, and `null` when it knows of none.
  A date still to come, kept while the device's clock was ahead, counts as
  none. `last_backup_earlier_key` is true when that backup needs an earlier
  recovery key than the workspace's current one; nothing is said about either
  key;
  `can_delete` is false where the device offers the app no owner check, and
  `unavailable` gives the reason when local workspaces cannot be used on
  this device (on iOS, when their directory could not be given complete
  file protection).
- `POST /api/device/local` with `{"name", "owner_name"}` creates one and
  opens it; `POST /api/device/local/{id}` opens one. Both answer the app's
  status, whose `local_id` names the open local workspace.
- `DELETE /api/device/local/{id}` asks for the device's owner check (Face ID,
  Touch ID or the passcode on iOS) and deletes the workspace only if it
  passes, every time: nothing the web view sends can skip the check. It
  answers `403 device.owner_check_declined` when the person cancels or fails
  it, and `403 device.owner_check_unavailable` where the device has none (no
  passcode set, and for now Android and desktop, which keep their local
  workspaces until they have one).
- Everything but the list answers `503 device.local_unavailable` while
  local workspaces cannot be used.
- **Storage:**
  - each workspace is an encrypted file in a `local` directory of its own;
  - its key is kept under a keychain name of its own, apart from a synced
    replica's;
  - the list of local workspaces (id, name, owner, created, last opened)
    is its own keychain entry;
  - on iOS the directory has complete file protection, and the open
    workspace's files are closed when the phone locks and reopened on the
    next request after it unlocks.
- **What never touches them:** sign-out and a wipe the server orders.
- **Sign-in:** a sign-in to an address whose workspace id matches a local
  workspace is refused with `device.workspace_local`.
- **One at a time:** one workspace is open at a time, whether local, synced
  or the demonstration.
- **Deleting:** deleting closes the workspace, deletes its files and
  destroys its key. The shell confirms with the member and asks for the
  phone's own owner check first. Backups already made stay where they were
  saved, but the device forgets their key, in iCloud Keychain too: restoring
  one then needs its recovery key.
- **Names:** workspace and owner names are 1 to 80 characters, without
  control characters or invisible formatting characters (zero-width and
  bidirectional controls), so a name cannot pass for another.
- **Keys and files:** a workspace's key and file are made only when the
  workspace is created. Opening one whose file is gone (a phone restored
  without the app's files keeps its keychain) fails with
  `local.files_missing`; one whose key is gone fails with
  `local.storage_unavailable`. Neither starts an empty database in its
  place, and the workspace can still be deleted.
- **One at a time:** creating, opening, closing and deleting are
  serialised. A delete holds the workspace until its files and key are gone,
  and signing in or opening the demonstration answers `local.busy` while
  a local workspace is open or changing.
- **Error codes:** `local.busy`, `local.name_invalid`,
  `local.owner_name_invalid`, `local.not_found`, `local.files_missing` and
  `local.storage_unavailable`. A request that reaches a workspace whose
  file is gone answers `409 storage.workspace_missing`, and one that
  arrives while the phone is locked answers `409 storage.workspace_locked`.

## Emptying the recycle bins

A server's worker purges [recycle bins](recycle-bin.md#recycle-bin) 15 days after
a record is deleted. In a local workspace the app does, under one stored
date (ADR 0055): while there is none, nothing is purged. The sealed files of
a record go with it, and by the same date so do files a record stopped
holding, and those of a deleted field or object, 15 days after.

- `GET .../recycle-bin` answers `{"set", "removes_from", "notice", "bins":
  [{"object", "plural_label", "records", "restorable"}], "files": [{"object",
  "plural_label", "files"}]}`. `set` says whether the date is
  set, and `removes_from` is the date, or what it would be if it were set
  now. `bins` names the recycle bins holding records that go once it comes;
  those of a turned-off plugin, and those tied to one as master or detail,
  directly or through other deleted records, are left out. `restorable` is
  false once the object itself was deleted: its bin no longer opens.
  `files` counts, by object, the sealed files that are erased once the date
  comes, whatever becomes of their record: those a record stopped holding,
  and those of a deleted field or object. The record can be one that `bins`
  counts too. The files a record in `bins` still holds are not counted: they
  go with it, or come back with it. Files a turned-off plugin hides, and those
  of the records left out of `bins`, are left out.
  `notice` asks the page to show the member the notice.
- `erased_from`, in a record's list of
  [removed files](record-files.md#routes), is the later of 15 days
  after the removal and this date, or `null` while no date is set.
- `POST .../recycle-bin/told` with `{"bins": [...], "files": [...], "dismissed":
  false}` reports that the page showed that notice in front, naming those
  objects' bins and files, or was in front with none to name. Without a date
  it sets one, 22 days ahead: the 15 days and 7 more. If a bin holding
  something, or files, were not named, no date is set, and the answer names
  them. Leaving `files` out names none. The notice stays until a report
  says `dismissed`. Any other body answers `400 recycle_bin.told_invalid`.

The date is set again, 22 days from the clock's new time, when the device's
clock is more than an hour earlier than the latest time the workspace has
seen or more than 7 days later. A smaller step back, as when a phone corrects
its clock, changes nothing and leaves that latest time where it was; a record
deleted meanwhile can go up to that hour early. The app compares them when the
workspace opens, every hour while it is open, before each purge transaction
and in the transaction of each delete, of a record, a field or an object. A
phone opened less than once a week therefore keeps deleted records for
longer, and may keep them without limit. A move forward of 7 days or less
is not noticed and shortens the 15 days, and the wait for the date, by as
much; several such moves add up and can use up both.

Turning a plugin on clears the date, and so does restoring a backup: the
member is told again before anything goes. The purge runs when the workspace
opens, when the app comes back to the front and hourly, never while the
phone is locked: a lock undoes the batch under way, which is done again
later. On a synced device neither route is served: the `GET`
answers `404 resource.unavailable` and the `POST` `403 sync.server_only`.

The one member of a local workspace may also [delete records for
good](recycle-bin.md#deleting-for-good) and [empty the
bin](recycle-bin.md#emptying-it) at any time, through the same routes as on a
server. That needs no date and sets none. The cut-off is the device's clock,
which also stamped the deletions: records deleted before it was set back can
lie ahead of it, and stay until it passes them. A batch, or a record with its
linked ones, still under way when the phone locks or the workspace is closed
or deleted answers `409 storage.workspace_locked`. It is undone, unless the
lock came just after it had committed: ask again what the bin holds before
saying what became of it. What earlier transactions removed stays removed. On a synced device all four routes answer
`403 sync.server_only`, the `GET` included. It drops the records at its next
sync, and counts a restore still waiting there as `unrestored` in the [draft
notices](objects.md#drafts-on-a-device), once for a record and the details
that came back with it.

## Address lookup on a device

Guided create's place step can fill in an address from the platform's
address engine (ADR 0046 §4): Apple Maps on iPhone, through MapKit, and
none elsewhere yet. Like local
workspaces, this is not part of the server's HTTP API: the app shell
serves it to its own web view only, and plugins cannot reach it.

- `GET /api/device/address-lookup` answers `{"available", "on",
  "engine", "provider", "company", "listsNumbers",
  "needsConnection", "countryUsed", "pauseMs", "minChars",
  "remainingToday"}`: `available` is false where the device has no engine
  to ask (then only `on: false` follows), `on` says whether lookup is on
  for this platform in the open workspace, and `pauseMs` is how long to
  wait after the member's last key. `provider` is the engine's name and
  `company` who receives what is typed. `listsNumbers` says that it knows
  a street's house numbers, so it can be asked before one is typed; Apple
  Maps does not. `needsConnection` says that it cannot be asked offline.
  `countryUsed` says whether suggestions are asked with a country now, and
  never which. `engine` is its stable id: a page must not decide
  anything by it.
- `GET /api/device/address-lookup/suggestions?text=` answers
  `{"suggestions": [{"title", "subtitle", "id"}], "provider"}`, at most 100
  (Apple Maps gives up to 15), those in one country first (below). `id` is
  the engine's own, only where it has one; Apple Maps has none. One of over
  512 characters is left out.
- `GET /api/device/address-lookup/place?text=&id=` answers `{"place",
  "provider"}`, where `place` is `null` or `{"line1", "street", "number",
  "postcode", "locality", "region", "country", "latitude", "longitude",
  "business"}`. `line1` puts the number where the country writes it
  ("Rua das Flores 12", "12 Main Street"). `street` and `number` are the
  same parts on their own: a street with a null `number` is one whose
  house number the member still has to give.
- **On by default, off where the workspace turns it off.** Lookup is on
  unless the open workspace's `address_lookup` setting
  ([workspace settings](objects.md#workspace-settings)) is `false` for the platform
  (`ios` on the iPhone). The shell reads it from the open workspace as its
  member for every request, so a change applies at once. Turned off, or
  with no workspace open, both lookups answer `403 address_lookup.off`,
  sending nothing. A synced device reads its replica's copy, which a sync
  brings up to date. The map's positions need a yes of their own,
  `saved_ios` ([the map](#the-map-on-a-device)).
- **Only what was typed or tapped is sent:** text of 3 to 200 characters without
  control characters, else `400 address_lookup.text_invalid`.
- **Suggestions look in one country first.** The shell gives the engine
  the country or, for an engine that takes one, a broad region as wide as
  the country: a fixed table of its own for AU, CA, DE, ES, FR, GB, IE, IT,
  NL, NZ, PT and US. The country is the one of the workspace's chosen
  `time_zone`; a zone of no single country gives none. While no zone is
  chosen, it is the country the device itself is set to: Region in the
  iPhone's Settings, read by the shell when it is needed, checked against
  ISO 3166-1 and not stored. It is read for suggestions and for
  `countryUsed`, and for nothing else. The device's position, time zone and language,
  its network and its SIM are never used. Nothing is sent for a device with
  no Region, or for a country not in the table when the engine takes only
  regions, as Apple Maps does. A request cannot give a country, and no
  answer names one. `place` and the map's positions send none, with any
  engine.
- **Paced and capped.** At most a few lookups a second
  (`429 address_lookup.too_fast`) and a daily cap for the device's member
  (`429 address_lookup.daily_limit`), counted across restarts. One that was
  never sent, such as without a connection, is not counted. The cap,
  the rate and the pause are configuration, under `plugins.device-places`
  in the app's `tauri.conf.json` (`dailyCap` 1,000, ceiling 2,000;
  `perSecond` 3, ceiling 5; `pauseMs` 300, from 200 to 2,000). A value
  that is missing, unreadable or outside its bounds falls back to the
  default.
- **Results are untrusted.** Every part is trimmed, stripped of control
  characters and cut to the address field's limits; the country is
  checked against ISO 3166-1 and dropped when unknown; coordinates out of
  range are dropped. The coordinates are for showing the pin only: Apple's
  terms do not let them be stored (ADR 0046 §4.4). A lookup answers no
  `building`, `unit`, `floor` or property reference (ADR 0053): the member
  types the first three, and a found address drops all four kept for the
  old one.
- **Nothing is kept** but today's count: no text, suggestion or result. The
  positions looked up for the map are the one exception, with their own
  rules ([the map](#the-map-on-a-device), ADR 0046 §4.4).
- **Error codes:** `address_lookup.off`, `address_lookup.unavailable`
  (`503`, the device has no maps), `address_lookup.text_invalid`,
  `address_lookup.too_fast`, `address_lookup.daily_limit` and
  `address_lookup.failed` (`502`, the provider did not answer).

### Place lists on a device

An app may carry a country's list of places, to find an address step by step
([ADR 0046](../adr/0046-guided-create.md) §4.5). The list is on the device, so
nothing here is sent, paced, capped or counted, and it works offline and with
lookup turned off.

- `GET /api/device/address-lookup` also answers `lists`: `null`, or `{"country",
  "steps", "credit", "statements", "licence", "minChars"}` for the list of the country in
  use, chosen as for suggestions. `steps` is in order, from `town`, `area`,
  `street`, and for a list that has them `number` and `postcode`. `areas` is there, as `"parish"`,
  when the areas are parishes and the towns municipalities. `credit` stands under each list and `statements` in Settings. It is there
  whatever `available` and `on` say.
- `GET /api/device/address-lookup/list?step=&under=&text=&skip=` answers `{"rows",
  "total"}`, 50 rows from `skip` on: the rows of `step` under the row whose id is `under`,
  that fit `text`. The first step needs `text`.
- A row is `{"id", "title", "other", "line", "near", "around", "shared",
  "leadsTo", "place"}`.
  `other` is the name in a second language, `line` says where it is, `near` that it
  is outside the place asked about, and `around` that it is listed for the town
  typed, such as a borough. `shared` says that another in
  the step has its name, on whatever page. `leadsTo` is the next step, or `null` for a street, whose
  `place` is `{"street", "locality", "region", "country", "district", "shared",
  "twice"}`: `region` is where the town is when the list has another of its name,
  `district` the first part of the postcode, `shared` says the town has another
  street of that name, and `twice` that one of them is in the same district.
- A row may also have `foundBy`, the other name that the text found it by, and `kind`,
  `"municipality"` or `"parish"`.
- **With numbers,** a street has its `place` and leads to `number`. A key with nothing to say is
  left out:
  - A street's `place` also has `area` and `postcodes`, all of its own.
  - A row of `number` has a `place` with the `number` and its `postcode`. A number with several
    has none, and leads to `postcode`. The numbers are those that begin with `text`; they are
    suggestions, and any other may be typed.
  - The rows of `postcode` are those of what `under` names: a number, a street (for a number it
    does not list, or none), or a town or area (for its addresses without a street, with an empty
    `street`). They include those of a street of the same name elsewhere in the town, and
    `line` says the area when they are not all in one. Each has a `place` with its `postcode` and `area`.
- **Error codes:** `address_lookup.no_list` (`404`),
  `address_lookup.list_invalid` (`400`) and `address_lookup.list_changed`
  (`409`): the id is from another release of the list, so the member picks again.
  After `no_list` the page reads the state again; after any other failure it says so and
  sends nothing to the maps by itself.
- **The list is untrusted.** Its SHA-256 is checked when the app is built and when
  the list is first opened, and one that fails is not offered.

Great Britain's list is made from OS Open Names, under the Open Government Licence
v3.0:

> Contains OS data © Crown copyright and database rights 2026.
> Contains Royal Mail data © Royal Mail copyright and database right 2026.
> Contains National Statistics data © Crown copyright and database right 2026.

To add a country, build its file with a program of its own, as
`crates/place-pack-gb` does, and add it to
`apps/device-shell/src-tauri/place-lists.json`.

Portugal's program is `crates/place-pack-pt`, whose list has numbers and postcodes. It is in
no app: it waits for the statistics office's own files
([ADR 0046](../adr/0046-guided-create.md) §4.5).

### Adding an address engine

An engine is one adapter and one entry, both in the shell's
`apps/device-shell/src-tauri/src/address_engines.rs`:

1. Implement `AddressSource`: `engine()` says who it is (a stable `id`,
   its `name` and the `company` that receives what is typed) and what it
   can do (`lists_numbers`, `needs_connection`, and the `hint` it takes: a
   region, a country or nothing), `suggest` answers suggestions and `find` the parts of
   one address. Both wait, so an engine may run on the device or ask the
   server's route (ADR 0046 §4.1). The shell drops a call that takes over
   15 seconds.
2. Add it to `engine_for`, the only place that chooses an engine. A
   platform without an entry has no suggestions, and addresses are typed.
   For a platform that has none yet, also: give `address_offers` in the
   shell's `app.rs` what the engine is built from and the platform's
   `DeviceRegion`, or `NoRegion`; and see that `ADDRESS_PLATFORM` there
   names it. The rest of the wiring is the same everywhere. A desktop first
   needs a name in `ADDRESS_LOOKUP_PLATFORMS`, which is a decision (ADR
   0046 §4.3).
3. Run the `contract` tests on it: give `contract::holds` a way to build
   the engine over canned answers.
4. Name it in `addressLookupProviders` in
   `apps/web/src/workspace/addressLookup.ts`, which the settings page uses
   on devices that have no such engine. Settings then offer that platform.
   In `addressLookupCountries`, list the countries of an engine that takes
   regions, and say `any` for one that takes a country or `none` for one that
   takes neither, so that Settings say what is sent. The shell's tests compare
   both with the engines.
5. Check the engine's terms, and get the consent that ADR 0046 §4.3 ("The
   engine contract") asks for, before it is switched on for anyone. That
   holds for the first engine on a platform too: a workspace that has
   lookup on has not agreed to a new company. The test
   `every_engines_company_is_one_agreed_to` fails until that is done.

What an engine may count on, and must do:

- The shell checks that lookup is on, waits, paces and caps before it
  calls, and checks every part of an answer after. An engine repeats none
  of it.
- `near`, a country with its region, is a hint, given only when the engine
  says it uses it. `find` gets none, whatever the engine: that is a privacy
  rule, so do not work a country out for it either.
- A suggestion may have an `id`, up to 512 characters, for an engine that
  finds a place by one. `find` gets it back as it was. It passes through the
  page, so it holds nothing secret. The shell checks its length and
  characters only: it does not remember which ids it handed out, so one may
  come back that it never gave, and an engine must treat it as untrusted.
  Apple Maps drops them. An id must not carry the country it was suggested
  with, plainly or not: `find` must not know it. Leave out an id that does.
- Say what stood in the way: `NotSent` for no connection or too many
  requests, which is not counted; `NoAnswer`; or `Other`, such as a
  refused key. The message goes to the log, so it holds no key and nothing
  the member typed. The page gets `address_lookup.failed`.
- A key stays inside the engine. On a phone or in a page a key can be read
  out, so an engine that needs one belongs behind the server's route.

## Pick from Contacts on a device

Guided create's customer step can fill in a new customer from one contact
the member picks from the phone's own Contacts: on iPhone, through the
system's contact picker (ContactsUI). The picker runs outside the app, so
the app sees only the contact the member chose and asks for no Contacts
permission. Like address lookup, this is the app shell's, served to its
own web view only; plugins cannot reach it.

- `GET /api/device/contact-pick` answers `{"available": bool}`: true only
  where the device has a picker (iPhone).
- `POST /api/device/contact-pick` shows the picker (a `POST`: it shows the
  member something) and answers `{"contact": null}` when they cancel, or
  `{"contact": {"givenName", "familyName", "organisation", "phones",
  "emails", "addresses"}}`: `phones` and `emails` are `[{"label",
  "value"}]` with the label as the phone shows it ("mobile"), and
  `addresses` are `[{"label", "line1", "postcode", "locality", "region",
  "country"}]`.
- **Picking saves nothing.** The step's fields fill in from the contact
  (by field type and name: first, last and full names, organisation,
  phone, email and address), the member chooses between several phones,
  emails or addresses, and edits and saves the step as usual. The address
  is offered to the next step that asks for one.
- **One pick at a time:** a second while the picker is open answers
  `409 contact_pick.busy`.
- **The contact is untrusted.** Every text is trimmed, stripped of control
  characters and cut to the platform's limits: names to 120 characters,
  as Contacts' people keep them, an organisation to a record name's 255;
  emails are checked loosely and kept to 254 characters; phones are kept
  as typed, up to 40 characters, and normalised by the save; at most 10
  phones, emails and addresses; address parts to the address field's
  limits, with the street kept as given and the country checked against
  ISO 3166-1. A contact with nothing usable is `null`.
- **Nothing is kept or logged** but a failure's message, never contact
  data.
- **Error codes:** `contact_pick.unavailable` (`503`, the device has no
  picker), `contact_pick.busy` (`409`) and `contact_pick.failed` (`502`,
  the picker could not be shown).

## Add to Contacts on a device

A record's page on iPhone offers **Add to Contacts** (ADR 0052), which
opens the system's own New Contact screen filled with the record's
person, so the phone shows who is calling. The member saves it with
**Done** or leaves with **Cancel**. The system's screen saves the contact
itself: Limiara never writes to the address book, never reads it, and asks
for no Contacts permission (the app has no Contacts usage string). Like
Pick from Contacts, this is the app shell's, served to its own web view
only; plugins cannot reach it.

- `GET /api/device/contacts/add` answers `{"available": bool, "on":
  bool}`: `available` only where the device has the New Contact screen
  (iPhone), `on` only while the open workspace's `contacts_export_ios`
  ([workspace settings](objects.md#workspace-settings)) is `true`.
- `POST /api/device/contacts/add` with `{"object", "record", "givenName",
  "familyName", "phones", "emails", "address"}` shows the screen and
  answers `{"result": "saved"}` once the member taps Done, or
  `{"result": "cancelled"}`. Nothing from the address book is returned.
- **What is filled in.** The web app chooses the values from the record
  as the member reads it, by field type and name only: the first text
  fields named like `first_name` and `last_name`, else one named like
  `client_name`, else the record's name; the record's own phone and email
  fields in field order, at most five of each; and its first address
  (`address` is `{"line1", "line2", "postcode", "locality", "region",
  "country"}` or `null`). A field the member may not read is passed over,
  and a masked value is no value. Nothing else is copied: no notes, no
  other fields, no link to the record, and the organisation is left
  empty. The button shows only when the device has the screen, the
  workspace allows it, and the record has a readable name and a phone
  number or email address.
- **Off unless the workspace allows it.** The shell reads the setting
  from the settings the device already keeps, afresh for each request,
  and answers `403 contacts_add.off` while it is off or no workspace is
  open.
- **Only the record's own readable values, each in its slot.** The shell
  reads the record and its object's description again through the bridge
  as the member, and refuses with `422 contacts_add.value_not_on_record`
  any value that is not one the member can read, unmasked, from a field
  of its kind: phones from phone fields, emails from email fields, the
  address from an address field, and the name from the record's name or
  a text field named as a name (`first_name`, `last_name`,
  `client_name`, never a company's). A record the member cannot read is
  `404 contacts_add.record_unavailable`.
- **Checked and limited.** Plain text without control, format
  (bidirectional overrides, zero-width), private-use or unassigned
  characters, as addresses refuse them; a given and a family name of at
  most 255 characters each; at most five phones of at most 40
  characters and five email addresses of at most 320; an address in the
  address field's shape and limits with an ISO 3166-1 country. Anything
  else, an unknown key included, is `400 contacts_add.invalid`.
- **One screen at a time:** `409 contacts_add.busy`.
- **Audited on Done.** A save is recorded with
  `POST /objects/{api_name}/records/{id}/device-contacts-exports` as the
  member, audited as `records.record.exported_to_device_contacts`; a Cancel
  records nothing. On a synced device the save is kept, with no values,
  and sent with the next push, so it is recorded when the phone is next
  online; a local workspace records it in its own audit trail at once. A
  failed attempt is tried again with the same id; when it still fails,
  the answer is `500 contacts_add.not_recorded`, never `saved`.
- **Error codes:** `contacts_add.unavailable` (`503`, the device has no New
  Contact screen), `contacts_add.off` (`403`), `contacts_add.invalid`
  (`400`), `contacts_add.record_unavailable` (`404`),
  `contacts_add.value_not_on_record` (`422`), `contacts_add.busy` (`409`),
  `contacts_add.not_recorded` (`500`, the contact was saved but the save
  could not be recorded) and `contacts_add.failed` (`502`, the screen
  could not be shown).
- **iOS versions.** `CNContactViewController(forNewContact:)`,
  `CNMutableContact` and `CNMutablePostalAddress` need iOS 9, older than
  the app's deployment target (iOS 14), so nothing is guarded.

## Directions on a device

Directions open in the member's own maps app
([ADR 0041 §3](../adr/0041-field-service.md)). This too is the app shell's,
served to its own web view only; only the iPhone app has it, and it has not
yet been checked on an iPhone.

- `GET /api/device/navigation` answers `{"available", "apps"}`: the
  `{"id", "name"}` of those of `apple`, `google` and `waze` the phone has,
  named by the shell. The Android and desktop
  shells answer `available` false, without `apps`.
- `POST /api/device/navigation` with `{"app", "to"}` opens directions by car
  in that app and answers `{"opened": bool}`, false for an app the phone
  does not have. `to` is `{"latitude",
  "longitude"}` or `{"address"}`, one line of at most 200 characters; any
  other member is `400 navigation.invalid`. The shell builds the link, one
  documented by each app, and checks it again before the phone opens it.
  `503 navigation.unavailable` says that this device opens none.

## Opening Messages on a device

A quick action's message
([ADR 0041 §9](../adr/0041-field-service.md#9-on-my-way-texts)) opens in
the phone's own Messages app, for the member to read, change and send.
Limiara sends nothing. Like Pick from Contacts, this is the app shell's,
served to its own web view only; plugins cannot reach it. Only the iPhone
app has it, and it has not yet been checked on an iPhone.

- `GET /api/device/message` answers `{"available": bool}`: true only in
  the iPhone app. A browser has no such route, and the Android and
  desktop shells answer `false`, so an action there only saves.
- `POST /api/device/message` with `{"to": "+351912345678", "body": "…"}`
  opens Messages to that number with that text written, and answers
  `{"opened": bool}`: whether the phone took the link. The request holds
  a number and a text, never a link; any other member of it is refused.
- **One scheme, built by the shell.** The shell builds
  `sms:<number>&body=<text>` itself and hands the phone nothing else. No
  other scheme can be opened through this route.
- **Checked again.** `to` is an optional `+` and 7 to 15 digits. `body`
  is 1 to 300 characters of plain text as the engine writes a message:
  no control, hidden, direction or private-use character and no line
  separator (the zero-width joiner and non-joiner stay). It is
  percent-encoded in full. Anything else, and a request over 8 KiB, is
  `400 message.invalid`; the web then says the message could not be
  prepared and offers no way to ask again, since the answer would be the
  same.
- **A typed native call.** The system plugin's call takes only a checked
  message link: `sms:`, one number, `&body=`, unreserved characters and
  whole percent-escapes (a lone `%` or `%zz` is refused), at most 4096
  bytes. The Swift half checks the same shape again before it opens.
- **Nothing is kept or logged** of the number or the text. A failure
  logs the platform's reason only when it is a plain word or code.
  Nothing is recorded as sent.
- **Error codes:** `message.invalid` (`400`) and `message.unavailable`
  (`503`, this device does not open Messages).
- **iOS versions.** `UIApplication.open(_:options:completionHandler:)`
  needs iOS 10, older than the system plugin's package requires
  (iOS 13), so nothing is guarded.

## The arrival prompt on a device

The arrival prompt (ADR 0041 §13) asks the member whether they are
starting when the phone reaches an address on today's schedule. It is the
app shell's, on the iPhone app only; elsewhere `available` is false and
the other calls answer `503 arrival.unavailable`. No route takes or
answers a position.

- `GET /api/device/arrival` answers `available`, `offered` (the open
  workspace has something to ask about), `enabled`, `radius_m` with
  `radius_min_m` and `radius_max_m`, `language`, `location`
  (`not_determined`, `denied`, `when_in_use` or `always`),
  `notifications` and `watched` (how many circles). It asks the member
  nothing.
- `PUT /api/device/arrival` takes any of `{"enabled", "radius_m",
  "language"}`. Turning it on makes the phone ask for the position
  permission; a refusal answers `403 arrival.location_denied` and leaves
  it off. A radius outside 50 to 500 answers `400
  arrival.radius_invalid`, anything else unexpected `400
  arrival.invalid`, no open workspace `409 arrival.no_workspace`, and a
  setting the device could not keep `500 arrival.not_saved`.
- `GET /api/device/arrival/prompt` waits up to 25 seconds for a
  question: `200` with `accepted` (the member already said yes on the
  lock screen), `question_here`, `accept`, `decline` and `records`
  (`object`, `id`, `name`, `action`, `version`: what is due at the place
  now, read as the member), or `204`. Saying yes is the page's ordinary
  quick-action call; these routes write no record.

A place asked about is not put to the page again until the phone has
left it and come back, across a restart of the app too. The phone's
native half keeps what that needs itself (ADR 0041 §13, "What was asked
outlasts the app"); no route reads or changes it.

## The activity in progress on a device

What is in progress on the phone's lock screen and in its Dynamic Island
([ADR 0054](../adr/0054-notifications-the-phone-writes.md)). It is the app
shell's, on the iPhone app on iOS 16.1 or later; elsewhere `available` is
false and a change answers `503 activity.unavailable`. No route takes or
answers a record.

- `GET /api/device/activity` answers `available`, `system` (`ready`, or
  `off_in_system` when the member turned Live Activities off for the app
  in the phone's settings), `language` (the lock screen's), `showing`
  (whether the phone is asked to show one now) and `activities`: what the
  open workspace declares for this member, each with `id`, `setting` and
  `label` (the plugin's words), `enabled`, and `object`, `when_field`,
  `when_values` and `since_field`, which a record's page uses to show
  the same time. `earlier` is the state before it, with its own `label`,
  `when_values` and `since_field`, and `arrival`, whether it also shows
  about when the member arrives, or `null`. `activities` is answered on every device, so that page
  works where the lock screen does not. With `?language=<tag>` the words
  are in that language; any other query answers `400 activity.invalid`.
- `PUT /api/device/activity` takes `{"activity", "enabled"}` together,
  `{"language"}`, or all three. Turning one on while Live Activities are
  off for the app answers `403 activity.off_in_system` and leaves it off;
  a declaration the workspace does not have for the member answers `404
  activity.not_offered`, anything else unexpected `400 activity.invalid`,
  no open workspace `409 activity.no_workspace`, more turned on than the
  device keeps (16) `409 activity.too_many`, and a setting the device
  could not keep `500 activity.not_saved`. Turning one off always ends
  what the phone shows.
- `GET /api/device/activity/opened` waits up to 25 seconds for the member
  to tap the activity: `200` with `object`, the API name of the object
  whose list the page opens, or `204`. It never names a record. One
  request waits at a time: a newer one makes an older one answer `204` at
  once.

The setting is the member's, for the open workspace on this device: it is
kept with the session or with the local workspace's entry, and starts off
for whoever signs in next.

## Reminders on a device

The notices the phone writes some minutes before the member's own records
([ADR 0054](../adr/0054-notifications-the-phone-writes.md) §5). They are
the app shell's, on the iPhone app; elsewhere `available` is false and a
change answers `503 reminders.unavailable`. No route takes or answers a
record.

- `GET /api/device/reminders` answers `available`, `system` (`ready`,
  `not_asked` while the phone has not asked the member yet, or
  `off_in_system`), `language` (the notices'), `lead_minutes`,
  `lead_options`, and `reminders`: what the open workspace declares for
  this member, each with `id`, `setting` (the switch's words), `text` (the
  whole notice with the lead time in it) and `enabled`. With
  `?language=<tag>` the words are in that language; any other query
  answers `400 reminders.invalid`.
- `PUT /api/device/reminders` takes `{"reminder", "enabled"}` together,
  `{"lead_minutes"}` (one of `lead_options`), `{"language"}`, or any of
  them at once. Turning one on has the phone ask the member for the
  notification permission, if it never did, and waits for the answer: a
  refusal, then or earlier, answers `403 reminders.off_in_system` and
  leaves it off. An answer that comes after the member turned a reminder
  off again answers `409 reminders.changed`, and one that comes once
  another workspace is open, or the member signed out and in again, `409
  reminders.no_workspace`; neither turns
  anything on. A declaration the workspace does not have for the member
  answers `404 reminders.not_offered`, anything else unexpected `400
  reminders.invalid`, no open workspace `409 reminders.no_workspace`,
  more turned on than the device keeps (16) `409 reminders.too_many`, and
  a setting the device could not keep `500 reminders.not_saved`. Turning
  one off always clears its notices.
- `GET /api/device/reminders/opened` waits up to 25 seconds for the member
  to tap a notice: `200` with `object`, the API name of the object whose
  list the page opens, or `204`. It never names a record. One request
  waits at a time: a newer one makes an older one answer `204` at once.

The setting is kept as the activity's is, and starts off for whoever
signs in next.

## The map on a device

The phone's own map under a page of the app
([ADR 0041](../adr/0041-field-service.md) §10), on the iPhone app only;
elsewhere `available` is false and the other calls answer `503
device.map_unavailable`. No route takes or answers a name, an address or a
position.

- `GET /api/device/map` answers `available`: this device draws maps and a
  workspace is open; and `ways_allowed`: the member said yes, in this
  workspace, to the phone sending where it is for a route they ask for; and
  `company`, who the device's maps send that to, or `null` without maps.
  `503 device.map_unavailable` when the maps did not say within 3 seconds,
  which is not a no: ask again.
- `PUT /api/device/map/ways` with `{"allowed": bool}` keeps that yes, or
  takes it back, with the stored session or the local workspace's entry.
  `204`, or `500 device.map_not_saved`; a no counts at once either way, ends a
  route under way, and, when it was not kept, may be a yes again once the
  app is opened anew.
- `POST /api/device/map` takes `page` (a word the page makes up for its
  session), `object`, `address` (an address field, or the key the card's
  `map.address` gave, handed back as it is) and `pins`, up to 50 of
  `{"record", "look", "detail"}` in the order they are numbered: `look` is
  `next`, `finished`, `stopped` or `other`, and `detail` up to 120
  characters VoiceOver says after the record's name. It may take
  `approximate`, the words VoiceOver adds for a pin that is only near its
  address, and `retry`, true to try again now what could not be looked up.
  The first request opens
  the session, which stays open with no pins and whatever a read answers;
  with the same `page`, the pins take the place of those before. It answers:
  - `map`, the session's number, and `change`, which counts its changes;
  - `read`, which counts the times the records may have changed: with a
    higher one the page reads its own list again;
  - `placed`, the ids that have a pin, and `unplaced`, those read and found
    without a position; one in neither has not been read;
  - where the device looks addresses up
    ([ADR 0046](../adr/0046-guided-create.md) §4.4), `approximate`, those of
    `placed` that are only near their address, and `missing`, why those of
    `unplaced` have no position, by id: `looking`, `not_found`, `waiting`
    (a lookup failed and is tried again), `off` or `undecided` (nobody has
    decided about looking saved addresses up). A record that is not looked
    up, being finished or not of the coming days, has no reason. Both are left out when empty;
  - while neither is known, `unread`: `loading`, `locked` (until the device
    syncs), `not_available` (the member cannot read the object or the field)
    or `failed` (it is tried again);
  - `picture_missing`; and, once each, `tapped`, the id of a record whose pin
    was tapped, and `position`, `off` or `denied`, when the phone stopped
    showing the member without being asked to.
- `PUT /api/device/map/view` takes `map`, `turn` (a number that grows with
  each view: a lower one that arrives late changes nothing), `frame` (`x`,
  `y`, `width` and `height` in the page's points), `covered` and `selected`
  (the id of the record whose pin is drawn larger, or null).
- `GET /api/device/map/next?map=&after=` waits up to 25 seconds for a
  change after the change `after`: `200` with the same answer as the
  `POST`, or `204`.
- `POST /api/device/map/position` with `{"map", "shown"}` shows the member
  where they are, or hides it. The first time, the phone asks them. It
  answers `position`: `shown`, `off` or `denied`.
- `POST /api/device/map/route` with `{"map", "record"}` asks the phone once
  for the way by car from where it is to that record's pin, and draws it
  ([ADR 0041 §10](../adr/0041-field-service.md)). The first time, the phone
  asks the member for their position. It answers `{"outcome", "seconds",
  "metres"}`, rounded to whole minutes and to 100 metres, or 1,000 from 100
  kilometres on. `outcome` is `found`, or why there is none, with the other
  two left out: `denied`, `off` (the phone's question was never answered, as with
  Location Services off), `imprecise` (only a rough
  position is allowed), `not_found`, `failed` or `later` (the app went
  behind, or the map changed meanwhile). Where the way starts is never
  answered. One found also answers `arrives_at`, in seconds since the Unix
  epoch: about when the member arrives, which the shell holds in memory. It is
  left out for a way of more than 12 hours, and when the record is no longer as
  it was asked for. `409 device.map_lookup_off` says that nobody allowed saved
  addresses to be looked up (`saved_ios`), `409 device.map_ways_not_allowed` that the
  member did not say yes; both are read again after the phone's question.
  `409 device.map_no_pin` says that the record is not on the map, `409
  device.map_other_route` that this map leads to another record, and `429
  device.map_too_many_routes` that six were asked for on this map, or
  twenty in the last hour.
- `GET /api/device/map/route?record=` answers `{"arrival"}`: `{"arrives_at"}`
  as the shell holds it for the record now, the same time the lock screen
  shows, or `null` when it is not known or not true any more
  ([ADR 0054](../adr/0054-notifications-the-phone-writes.md#the-arrival-time)).
- `DELETE /api/device/map?page=` ends the session with that word. It waits
  for no read, and the word opens nothing again.

The session ends by itself when the workspace closes, when the page is
loaded again and when, with the app in front, neither a `POST` nor a `next`
has waited for 15 seconds. A `next` the page gave up still waits its 25
seconds, so a map whose end was never heard stays drawn for some 40 seconds
at worst. A call that names one that ended answers `410 device.map_gone`. The
other refusals are `400 device.map_invalid` and `409
device.map_no_workspace`.

## Speech on a device

Voice answers and voice notes (ADR 0051) turn what the member says into
text with the phone's own recogniser, on the device only: on iPhone, the
Speech framework with on-device recognition required, so nothing said
leaves the phone and no recording is kept. Like Pick from Contacts, this
is the app shell's, served to its own web view only; plugins cannot reach
it. The web app in a browser offers no microphone.

- `GET /api/device/speech?language=pt-PT` answers `{"available": bool}`:
  true only where the language can be recognised on the device. It asks
  the member nothing. The web asks in the member's language in Limiara
  (ADR 0042), with Portuguese as `pt-PT`.
- `POST /api/device/speech` with `{"language": "pt-PT"}` listens once (a
  `POST`: the first time, the phone asks for the microphone and speech
  recognition, with Limiara's reasons) and answers `{"transcript": "…"}`,
  or `{"transcript": null}` when nothing was heard. Listening ends at
  Done, after two seconds of silence once the member has spoken, after
  eight seconds if they say nothing, or after one minute.
- `POST /api/device/speech/stop` is Done: the listen under way ends and
  answers what it heard. It answers `204`, with or without one.
- **Speaking saves nothing.** The text fills what the member then checks,
  edits and saves as usual.
- **One listen at a time:** a second while one is under way answers
  `409 speech.busy`.
- **The transcript is untrusted.** Control characters are dropped, runs
  of space are made one and it is cut to 4,000 characters.
- **Nothing is kept or logged** but a failure's message, never what was
  said.
- **Error codes:** `speech.language_invalid` (`400`, not a language tag),
  `speech.denied` (`403`, the microphone or speech recognition is turned
  off for the app in Settings), `speech.unavailable` (`503`, the device
  cannot recognise the language on the device), `speech.busy` (`409`) and
  `speech.failed` (`502`, the phone could not listen).

## Photos on a device

A record's photos ([record files](record-files.md), ADR 0055) are taken or
chosen by the app, never sent by the page. These routes exist on an iPhone with a
[local workspace](#local-workspaces-on-a-device) open. Elsewhere `GET` answers that
there is neither a camera nor a library, and `POST` answers `503
photos.unavailable`. No released app offers them yet.

- `GET /api/device/photos` answers `{"camera": bool, "library": bool}` and
  asks the member nothing.
- `POST /api/device/photos` with `{"object", "record", "field", "from"}`, where
  `from` is `camera` or `library`, first checks that the member may change the
  field and that it has room. Then it opens the camera or the system's photo
  picker and answers once the member is done:
  `{"cancelled": bool, "added": [id], "kept": [id], "not_added": [{"code", "file"}]}`.
  `kept` ones are held by the app, which saves them itself after the
  unlock. Those in `not_added` are gone, each with why and an id. Each photo is made smaller, turned the right way up and freed of
  everything but the picture before it is stored.
- `GET /api/device/files` answers `{"waiting": [...], "refused": [...]}`: the
  photos and signatures of the open workspace still to be saved, and those that
  could not be. Each is `{"file", "object", "record", "field", "kind", "at"}`,
  and a refused one has its `code` as well. Every photo in a `not_added` is
  among the refused, since the page that asked may be gone. Only those of a
  record and a field the member may read are there. While the phone is locked it
  answers `409 storage.workspace_locked`.
- `DELETE /api/device/files/refused/{file}` answers `204`: the member saw it, in
  the notice or in the answer to `POST`. The same id counts for both.

`waiting` is in memory and ends with the app. `refused` is kept in the workspace,
the last 100, until each is deleted here or its record is purged. One that was
refused while the workspace was closed or locked is written once it is open
again, and lost if the app ends first.

| Code | When |
| --- | --- |
| `photos.denied` (403) | The member has not allowed the camera; the library still works |
| `photos.restricted` (403) | A restriction on the phone, such as Screen Time, keeps the camera off; the library still works |
| `photos.unavailable` (503) | There is no camera or picker here |
| `photos.busy` (409) | One of them is open already |
| `photos.failed` (502) | The phone answered nothing usable |
| `photos.not_fetched` | A chosen photo is kept online and did not come within a minute |
| `photos.too_large` | It is over 100 MB or 100 megapixels |
| `photos.not_an_image` | It is not a picture of a type the app takes |

The last three stand in `not_added`, as does the engine's own code for a photo
it refused. A field without room answers `records.too_many_files`, and with too
many images waiting `409 files.too_many_waiting`.
