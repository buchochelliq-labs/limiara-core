# 0052: Add to Contacts on the phone

<!-- cspell:words Adicionar Permitir -->

## Status

Proposed (2026-12-22). Both slices are built: the setting (slice 1) and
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
  `record.exported_to_device_contacts`, with the record, the member and the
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
- The shell re-reads the record through the bridge as the member and
  refuses any value that is not one of its readable, unmasked values, so a
  page cannot fill the screen with anything else.
- The save is recorded through a record route,
  `POST .../records/{id}/device-contacts-exports`, which the engine audits
  at once on the server and in a local workspace, and which a synced
  device's replica keeps (a table with the record and time, no values)
  until its next push. The server records a save for a record the member
  has lost access to since; one that does not exist gets the same answer
  with nothing recorded, as record ids follow a sequence and a different
  answer would say which records exist.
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
  `record.exported_to_device_contacts`.
