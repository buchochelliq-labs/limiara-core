# 0052: Add to Contacts on the phone

<!-- cspell:words Adicionar Permitir -->

## Status

Built (proposed 2026-12-22). Both slices are in: the setting (slice 1) and
the New Contact screen from a record (slice 2); see As built.
Builds on ADR 0040 (local capabilities), ADR 0041 (field service), ADR 0046
(guided create, Pick from Contacts and the workspace settings it added) and
ADR 0016 (record access).

Agreed in discussion (2026-12-22):

- A member can save a record's person to the **phone's own Contacts**, so
  the phone shows who is calling when a customer rings back.
- It is **off by default**. An administrator turns it on for the
  workspace.
- iPhone first. Android and the web app are not part of this ADR.

## Context

Pick from Contacts (ADR 0046) brings a person from the phone's Contacts
into Limiara. The other direction is often asked for: an engineer wants a
customer's number saved so the phone shows their name on an incoming call.

Saving to the phone's Contacts is different from anything Limiara does on a
phone today. Everything else the phone keeps is Limiara's own offline copy,
which follows the member's access: it is filtered by what the member may
read, cleared when they leave the workspace or are signed out, and never
leaves Limiara's storage. A saved contact is none of those things:

- it lives in the phone's address book, outside Limiara;
- it is often synced to the member's personal account and their other
  devices;
- removing the member from the workspace, or their access to the record,
  does not remove it, and Limiara cannot see or remove it later.

That is why some workspaces will not want it, and why it is off until an
administrator turns it on.

## Decision

### 1. What the member sees

- On a record's page on iPhone, **Add to Contacts** is offered when the
  workspace allows it and the record has at least a name and one phone
  number or email address the member can read.
- It opens the system's own **New Contact** screen, filled in with the
  record's name, phone numbers, email addresses and address that the member
  can read. Nothing else is copied: no notes, no custom fields, no record
  link or identifier.
- The organisation is left **empty**. A person is just a person: a
  customer is not part of the workspace's company, so the workspace's name
  is never filled in. Filling it from the organisation a person belongs to
  (an employee's or a partner's company) waits for record types; see
  Follow-up.
- The member checks it and taps **Done** to save, or **Cancel**. Limiara
  never saves a contact without that tap, and never edits or deletes an
  existing contact.
- No Contacts permission is asked for: the system's New Contact screen
  saves the contact itself, so Limiara never reads the address book for
  this.

### 2. Off by default; an administrator turns it on

- A workspace setting, **Allow Add to Contacts** (`contacts_export_ios`),
  is off by default. Turning it on or off needs a permission of its own,
  `contacts.export.manage`, held by the workspace administrator role by
  default. The change is audited like other workspace settings.
- The setting is read with the member's other workspace settings. When it
  is off, the action is not offered and the shell refuses it.

### 3. The shell's part

- The shell adds a local route, `POST /api/device/contacts/add`, to the
  contacts plugin that serves Pick from Contacts. It takes the values to
  show, already filtered by the web app from what the member can read, and
  answers `saved`, `cancelled` or an error. It returns nothing from the
  address book.
- The shell checks the input: a name of at most 255 characters, at most
  five phone numbers and five email addresses, each within the platform's
  field limits, and an address in the platform's address shape. Anything
  else is refused with a stable code, as the other local routes do.
- The shell refuses the route when the workspace setting is off, from the
  settings it already syncs, so a page cannot offer it on its own.

### 4. Audit

- Each tap of **Done** is recorded as an audit event,
  `records.record.exported_to_device_contacts`, with the record, the member and the
  time, and no values. It is sent like the phone's other queued changes, so
  it is recorded when the phone is next online. A **Cancel** is not
  recorded.

## Alternatives considered

- **On by default.** Easier for small teams, but it would copy customers'
  details to personal phones in every workspace before anyone decided it
  was acceptable. Rejected: the decision belongs to the administrator.
- **Saving silently, with the Contacts permission.** Faster, but Limiara
  would need to read and write the whole address book. Rejected: the
  system's New Contact screen needs no permission and shows the member
  exactly what is saved.
- **A vCard file to share.** Works on every platform, but the member can
  send it anywhere, and nothing records it. Not now.

## Consequences

- Customers' details may exist outside Limiara on members' phones and
  personal accounts. Workspaces that allow it should say so in their own
  data-protection notices; Limiara records who added whom, and when, but
  cannot remove the copies.
- A new workspace setting and permission, and a new audit event.
- The contacts plugin gains a second route; Pick from Contacts is
  unchanged.

## Slices

1. The workspace setting, its permission and audit, and the setting in
   Workspace settings on the web.
2. The shell route and the iOS New Contact screen, and **Add to Contacts**
   on the record page, with the audit event.

## As built (slice 2)

- The record page's button follows the Call button's pattern: the
  record's own fields, found by type and name (the names Pick from
  Contacts reads), never a plugin's objects. The name is the first and
  last name fields, else a field named like `client_name`, else the
  record's name.
- The shell re-reads the record and its object's description through the
  bridge as the member and refuses any value that is not one of its
  readable, unmasked values from a field of its kind (a phone from a phone
  field, an email from an email field, the address from an address field,
  the name from the record's name or a text field named as a name), so a
  page cannot fill the screen with anything else. Text with control,
  format (bidirectional, zero-width), private-use or unassigned
  characters is refused, as addresses refuse it; a given and a family
  name are each at most 255 characters, and the web offers the button
  only within that.
- The save is recorded through a record route,
  `POST .../records/{id}/device-contacts-exports`, which the engine audits
  at once on the server and in a local workspace, and which a synced
  device's replica keeps (a table with the record and time, no values)
  until its next push. The server records a save for a record the member
  has lost access to since; one that does not exist gets the same answer
  with nothing recorded, as record ids follow a sequence and a different
  answer would say which records exist.
- **A local workspace** (the phone-only workspace, with no server) does
  the same: its owner turns the setting on in its own settings, the bridge
  serves the route, and Done is audited in the workspace's own trail
  under the rules below.

### Adversarial review (2026-12-22)

- **Each save has an id.** The device sends the id it queued the save
  under; the server keeps the ids it took, per member
  (`device_contacts_exports`, with RLS on Postgres), and records an id it
  already has once, in the same transaction as the audit entry. The shell
  tries a failed attempt again with the same id and answers
  `contacts_add.not_recorded`, not `saved`, if it still fails.
- **Saves go after the records.** The sync sends saves after pushing
  records, and a save waits on the device while its record is one the
  device made and the server does not have yet, so a save for a record
  made offline is recorded once the record arrives. A failing send keeps
  the saves for the next sync and does not hold back the records or the
  pull.
- **The replica keeps every save.** It no longer checks the record again
  when Done is tapped (the shell did before showing the screen), so a
  record deleted or revoked while the screen was open is still recorded.
  Past 10,000 waiting saves it warns but never drops one: each stands for
  a contact that has already left Limiara.
- **The server checks what it is told.** It refuses a save while the
  setting is off (`403 device_exports.off`). A save a device kept from
  while the setting was on is recorded, flagged `setting_off`, when the
  device says it made it before the settings last changed: the record of
  a copy that already left Limiara matters more than the setting's
  current value (§4), and the server cannot tell such a save from a new
  one otherwise. A device keeps a refused save for a later sync. The
  device's time is kept as `exported_at_claimed` beside the server's
  `received_at`; a time older than 90 days (the longest offline lease) is
  refused, and one more than a day ahead is recorded at the server's
  time and flagged `clock_ahead`. A member may send 300 saves an hour;
  past it they are refused with `429 device_exports.rate_limited` and the
  device sends the rest later.
- iOS: `CNContactViewController(forNewContact:)`, `CNMutableContact` and
  `CNMutablePostalAddress` need iOS 9, below the app's deployment target
  (iOS 14). The app has no Contacts usage string, as none is needed.

## Follow-up

- **Record types for people.** A person could be a customer, an employee
  or a partner. An employee or a partner belongs to a company or
  organisation, and Add to Contacts would then fill in that organisation's
  name; a customer's stays empty. That needs record types (or subtypes) on
  an object, which the platform does not have yet. Tracked on the roadmap.

## Decided

- Names (2026-12-22): **Add to Contacts** (pt: **Adicionar aos
  Contactos**) and **Allow Add to Contacts** (pt: **Permitir Adicionar aos
  Contactos**).
- Organisation (2026-12-22): left empty; never the workspace's name.

## Open questions

- Key names: `contacts_export_ios`, `contacts.export.manage` and
  `records.record.exported_to_device_contacts`.
