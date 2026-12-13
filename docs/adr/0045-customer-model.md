# 0045: The customer model

## Status

Proposed (2026-12-13). A design decision only: nothing in it is built yet.
Builds on ADR 0015 (metadata-driven objects), ADR 0028 (relationships and
lookup filters), ADR 0035 (Contacts on the object engine), ADR 0037 (the
sales pipeline), ADR 0038 (personal data protection), ADR 0041 (field
service) and ADR 0022 (automations). It changes the target model of
ADR 0035 §1 before any workspace has cut over, and the Contacts lookups
that ADR 0037 and ADR 0041 plan.

Agreed in discussion before writing (2026-12-13):

- Customers follow the model of Salesforce's industry clouds
  (Communications, Energy & Utilities): an **Account** with a type, a
  **Contact** who is always a person, an **Account contact** relating a
  person to any number of accounts with roles and dates, and a
  **Property** with the accounts related to it over time.
- A property is a shared place, the address, with a history of who was
  related to it and when. It is named **Property** (Imóvel).
- The record linking someone to a property is a **Property contact**
  (Contacto do imóvel) with a Role field, start and end dates and history.
- A property has one **primary contact** at any time, who may be the
  tenant rather than the landlord.
- On the work: **reported by** is fixed on the request; the **client** is
  on the job, can change, and keeps its history; the **on-site contact**
  is per visit and defaults to the property's primary contact on the
  visit's date.

The names in §1 that were not agreed in that discussion are proposals,
listed under Open questions for review.

## Context

Contacts today has Person and Organisation, and ADR 0035 moves both onto
the object engine unchanged, with a person's organisation as a single
lookup. That is enough for an address book, and not for the work that is
next:

- **Field service** (ADR 0041) needs to know where the work is, who asked,
  who it is for and who will be there. The same flat is let to one tenant
  and then another; the landlord or a letting agent stays. A leak reported
  by one tenant may be fixed when the next one lives there. Requests and
  jobs today hold the client as typed text and the address on each record,
  so none of this history exists.
- **Quotes and invoices** (ADR 0037 §10, ADR 0041 §14) need to separate
  who we serve from who pays: a letting agent pays for work at a tenant's
  flat; a business has an invoicing arrangement separate from its sites.
- **A person belongs to more than one organisation**, with a role in each:
  a property manager at a letting agent who also rents their own flat.
  One organisation lookup on Person cannot say that.

Salesforce solved this in its industry clouds with the model this ADR
follows, so administrators trained on Salesforce recognise it, which is
the parity goal (#125). Dynamics' "Customer" field (an account or a
contact) and Odoo's single partner model were considered too
(Alternatives).

No workspace has cut over to ADR 0035's engine objects
(`platform.migrations.cutover_enabled` is off by default and no workspace
has turned it on), so the target model can still change without moving
any live engine data. The typed Contacts store and its v1 API keep
working throughout.

## Decision

### 1. Objects and names

| Object (API name) | Label / plural (EN) | Label / plural (pt-PT) | Prefix | Plugin |
| --- | --- | --- | --- | --- |
| `platform.contacts:account` | Account / Accounts | Conta / Contas | `org` | Contacts |
| `platform.contacts:contact` | Contact / Contacts | Contacto / Contactos | `per` | Contacts |
| `platform.contacts:account_contact` | Account contact / Account contacts | Contacto da conta / Contactos da conta | `acr` | Contacts |
| `platform.fieldservice:property` | Property / Properties | Imóvel / Imóveis | `prp` | Field Service |
| `platform.fieldservice:property_contact` | Property contact / Property contacts | Contacto do imóvel / Contactos do imóvel | `pct` | Field Service |

- Account and Contact keep the prefixes `org` and `per` that ADR 0035 §1
  gives Organisation and Person, so every public id the typed store has
  issued stays valid after migration (§8).
- Account, Contact and Account contact belong to Contacts, which already
  owns people and organisations. Property and Property contact belong to
  Field Service, the first plugin that needs places; if another plugin
  needs them they move to Contacts in a later change (Open questions).
- All five use `read_write` sharing to start, as ADR 0035 §1 does, and
  track history.

### 2. Fields

API names are `<namespace>:<name>` as usual; the standard fields of
ADR 0014 (name, owner, created and updated stamps) are not repeated.

**Account**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `type` | Type / Tipo | picklist, required | Consumer (Particular), Business (Empresa), Billing (Faturação); history tracked |
| `parent_account` | Parent account / Conta principal | lookup to Account | no cycles (§7, E3); history tracked |
| `primary_contact` | Primary contact / Contacto principal | lookup to Account contact | limited to this account's current account contacts (§3) |
| `email` | Email / Email | email | `personal` |
| `telephone` | Telephone / Telefone | phone | `personal` |
| `tax_number` | Tax number / NIF | text, `max_length` 20 | `personal`; purpose "Invoice the account" |
| `billing_address` | Billing address / Morada de faturação | address | `personal`; purpose "Invoice the account" |
| `website` | Website / Site | url | shown for Business (§6) |
| `invoice_email` | Invoice email / Email para faturas | email | `personal`; shown for Billing (§6) |

There is no Service type: the place the service happens is the Property.

**Contact**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `first_name`, `last_name` | First name, Last name / Nome próprio, Apelido | text | name composed from them (ADR 0035 G17); last name required |
| `email` | Email / Email | email | `personal`, indexed |
| `telephone` | Telephone / Telefone | phone | `personal` |
| `mobile` | Mobile / Telemóvel | phone | `personal` |
| `tags` | Tags / Etiquetas | text list | as ADR 0035 G7 |

A contact has no account lookup of its own: every relationship to an
account is an Account contact.

**Account contact**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `account` | Account / Conta | lookup to Account, required | `delete_behaviour = "restrict"` |
| `contact` | Contact / Contacto | lookup to Contact, required | `delete_behaviour = "restrict"` |
| `roles` | Roles / Funções | multi-picklist | Household member (Membro do agregado), Employee (Funcionário), Decision maker (Decisor), Billing contact (Contacto de faturação), Site manager (Responsável no local) |
| `job_title` | Job title / Cargo | text | |
| `start_date` | Start date / Data de início | date | |
| `end_date` | End date / Data de fim | date | not before the start date (validation rule) |

**Property**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| standard `name` | Name / Nome | text | defaults to the address's first line in the wizard; a member may name it ("Flat 3B") |
| `address` | Address / Morada | address, required | `personal`; purpose "Know where the work is done" |
| `primary_contact` | Primary contact / Contacto principal | lookup to Property contact | limited to this property's current property contacts (§3); history tracked |
| `access_notes` | Access notes / Notas de acesso | long text | `personal`; purpose "Get into the property for the work" |

**Property contact**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `property` | Property / Imóvel | lookup to Property, required | `delete_behaviour = "restrict"` |
| `account` | Account / Conta | lookup to Account, required | `delete_behaviour = "restrict"` |
| `contact` | Contact / Contacto | lookup to Contact | optional: the person at that account for this property, such as a letting agent's property manager |
| `roles` | Role / Função | multi-picklist | Owner (Proprietário), Tenant (Inquilino), Occupant (Ocupante), Managing agent (Gestor do imóvel) |
| `start_date`, `end_date` | Start date, End date / Data de início, Data de fim | date | as on Account contact |

A Property contact names an account, not only a person: Ana as a tenant is
her household account (§4), a letting agent is its business account, and
the optional contact says which of the agent's people deals with this
property. `delete_behaviour = "restrict"` keeps relationships from being
cleared silently: an account with relationships is archived, not deleted.

### 3. Relationships over time, and primaries

Account contact and Property contact are both relationships with dates:

- **Current** means the start date is empty or not after today, and the
  end date is empty or not before today. Nothing is deleted when a
  relationship ends: setting its end date ends it, and the record and its
  history stay. Lists, related lists and lookups default to current
  relationships; an "All, including ended" view shows the rest.
- **One primary at a time.** Property and Account each hold a
  `primary_contact` lookup to one of their own current relationships,
  enforced by a lookup filter on the target's `property` (or `account`)
  being the record itself and its dates being current. That needs a
  `$record` binding in lookup filters (§7, E1). Because it is one field,
  there cannot be two primaries, and its field history is the history of
  who was primary when.
- **A primary that has ended stays set** until someone changes it: the
  date passing changes no data. Pages and cards show it as ended, and
  ending a primary relationship through the platform's End action asks
  for the next primary (the guided create ADR designs that action).
- **Who was there on a date** is a query on the relationship's dates,
  so a job's history page can show who lived at the property when it was
  reported and when it was done.

### 4. Individuals: household accounts

A one-person business logging "Ana, leaking boiler" should not have to
make an account and a contact. Salesforce answers this with Person
Accounts; this platform answers it without merging the two objects:

- **New individual** creates, in one composite (ADR 0023), a Consumer
  account named after the person, a Contact, and an Account contact with
  the role Household member, set as the account's primary. On a device it
  runs on the replica like any composite and syncs with the queue.
- Members see one step, "Who is the customer?", which either picks an
  existing account or contact or makes a new individual or business. The
  guided create ADR designs that step; this ADR fixes what it creates.
- The account's name is set from the person once, at creation, and is
  then the account's own: renaming the contact does not rename the
  household (Open questions).
- A contact may exist without any account (for example a supplier's
  engineer logged against a visit); nothing creates an account for them
  unless a member asks.

### 5. Who is who on the work

Field Service's objects gain these fields. All are lookups with history
tracked, so a change shows who changed it and when.

| Object | Field | Label (EN / pt-PT) | Target | Behaviour |
| --- | --- | --- | --- | --- |
| Request | `property` | Property / Imóvel | Property | where the work is asked for |
| Request | `reported_by` | Reported by / Comunicado por | Contact | the person who reported it; set when the request is made and kept |
| Request | `account` | Account / Conta | Account | the account they reported for, usually their household or business |
| Job | `property` | Property / Imóvel | Property | from the request |
| Job | `account` | Client / Cliente | Account | who the work is for; may change, with history |
| Job | `billing_account` | Billing account / Conta de faturação | Account | who pays; empty means the client |
| Visit | `on_site_contact` | On-site contact / Contacto no local | Contact | who will be there; per visit |

- **Reported by stays.** If Ana reports a leak in 2024 and it is fixed in
  2025 when João lives there, the request still says Ana reported it.
- **The client may change.** When Ana's tenancy ends and João's begins,
  the job's client moves to João's account. The field's history says it
  was Ana's account until that date. Ending a property relationship that
  is the client of open jobs offers to move them to the new primary; it
  never moves them silently (the End action, guided create ADR).
- **The on-site contact is per visit.** New visits default it to the
  contact of the property's primary property contact, or that account's
  primary contact when the property contact names none, as they are on
  the visit's date. The member may change it. The default is filled in
  by whatever creates the visit (the wizard, a quick action); the engine
  has no field defaults computed from related records.
- **The property, not the job, holds the address.** Requests, jobs and
  visits keep their address fields while workspaces move over and show
  the property's address once a property is set (§10).

### 6. Fields shown for some types

Account's types need different fields. Record types (#195) would give
each type its own layout, picklist values and create rights; they are a
large change. The first step is smaller:

- A field may declare `shown_for = { field = "type", values = ["business"] }`,
  naming a picklist field of the same object and some of its values.
  Forms and record pages show the field only when the record's value is
  one of them; the field keeps its value when the type changes, and
  a required field that is hidden is not required.
- **It is presentation only.** It is not a permission and hides nothing
  from the API, queries, reports, the assistant bridge or exports. A
  value that must be protected uses a field permission (ADR 0035 G5) or
  a classification (ADR 0038), as any other.
- Record types, when they come, take over these declarations as the
  layouts of the matching types.

### 7. Engine additions

Each is domain-neutral, serves every object, and ships with both stores,
the API, the device replica and conformance tests.

| # | Addition | Why here |
| --- | --- | --- |
| E1 | **`$record` in lookup filters.** A filter may compare the target's field with a field of the record being edited, including its id (`property = $record.id`). On a new record not yet saved, `$record.id` matches nothing. | One primary at a time (§3). Today a filter can reference only the target (ADR 0028). |
| E2 | **Current-relationship filters.** `TODAY` in lookup filters and list views (`start_date <= TODAY AND (end_date = null OR end_date >= TODAY)`), evaluated in the workspace's time zone. | Current relationships (§3). |
| E3 | **Hierarchy lookups.** A lookup to its own object may declare `hierarchy = true`; a write that would make a cycle is refused with `records.hierarchy_cycle`, and depth is limited to 10. | Parent account. |
| E4 | **Auto-numbered names.** An object may declare `name_auto = { prefix = "PC-", digits = 6 }`; the engine names each record from a per-object sequence and refuses writes to the name. Devices number offline records from their own range (ADR 0031) and the server renames them on sync. | Account contact and Property contact have no natural name. A name composed from the two lookups' names would show a record's name to a member who cannot read that record, so it is not used. |
| E5 | **`shown_for`** (§6). | Account types. |
| E6 | **Related lists through relationship objects** (#390): the account page lists its contacts through Account contact, showing the contact's fields beside the relationship's roles and dates; the same for a contact's accounts and a property's accounts. | Without it a member sees relationship records, not people. |

Related-to traversal in queries and the guided create wizard are designed
in the guided create ADR, not here.

### 8. Changes to ADR 0035

ADR 0035's migration copies Contacts' typed store into engine objects and
keeps the v1 API as a compatibility layer. Its target changes; its method
does not (dry run, copy, catch-up, verification, rollback, cutover):

- **Person becomes Contact** (`platform.contacts:contact`, prefix `per`),
  with the same fields and the name split of G17. Mobile is new and empty.
- **Organisation becomes Account** (`platform.contacts:account`, prefix
  `org`) of type Business, with its email and telephone.
- **A person's organisation becomes an Account contact**: current, no
  roles, no start date. A person without an organisation gets no account;
  the migration does not invent households.
- **The dormant objects are replaced.** ADR 0035 slice 2 installed
  `person` and `organisation` dormant and empty in every workspace. A
  manifest upgrade retires them and installs the three new dormant
  objects; none of them has ever held records, which the upgrade checks
  and refuses otherwise.
- **The v1 compatibility layer** maps v1 people to contacts and v1
  organisations to accounts of every type. A v1 person's `organisation`
  reads as the account of the person's earliest-started current Account
  contact; writing it ends that relationship and starts one to the new
  account. Accounts of other types appear in v1 as organisations; v1
  clients cannot see types, relationships or dates, and the v1 API is
  deprecated as ADR 0035 §3 planned.
- **Activities' allowlists** (ADR 0035 §7) name Contact in *Who* and
  Contact and Account in *Related to*, added at cutover as planned.
- Delivered work this changes: the slice 2 manifest, the migration tool's
  mapping (slice 3), and the compatibility layer (slice 4). The engine
  gaps of slice 1 are unaffected.

### 9. Changes to ADR 0037 (Sales)

- An opportunity's account is a lookup to Account; its contact roles
  (ADR 0037 §6) name Contacts.
- Lead conversion (#389) creates or matches an Account (Business when the
  lead has a company, otherwise a new individual as in §4), a Contact and
  their Account contact, then the opportunity.

### 10. Changes to ADR 0041 (Field Service)

- Field Service gains Property and Property contact (§1, §2) and the
  lookups of §5, and depends on Contacts. Its `client_name` and
  `client_phone` text fields and the address fields on requests, jobs and
  visits stay while workspaces move over: before a workspace's Contacts
  objects are in service the wizard fills the text fields as today, and
  afterwards it fills the lookups. A later change offers to match
  existing requests and jobs to accounts and properties, and then retires
  the text fields (values kept, as the engine retires fields).
- The Jobs app's cards and reports that show `client_name` move to the
  client account's name.

### 11. Permissions, personal data and security

- **No new permissions.** The five objects use object permissions per
  role and record sharing like any other. Reading a relationship does not
  give access to the records it links: a member who can read a Property
  contact but not its account sees the account's id and not its name,
  because the engine leaves out names of targets the reader cannot read
  (`related`, docs/api/objects.md). This is why relationship names are
  auto-numbered (E4) rather than composed from the linked records' names.
- **Personal data.** Contact details, tax numbers, billing addresses,
  property addresses and access notes are classified `personal` with
  purposes, so ADR 0038's masking, revealing and exports apply. A
  property's address is personal data because it says where someone
  lives. Names stay `internal`, as ADR 0038 §2 decided for Contacts.
- **Access notes** can hold key-safe codes and alarm details. They are
  `personal`, never in search, never sent to the OS index or the
  assistant bridge's summaries (ADR 0034 §7), and an administrator may
  raise them to `sensitive`.
- **History is personal data too.** Who lived at a property and when is
  kept in relationship records and field history. ADR 0038 does not yet
  design erasure; when it does, erasing a person must remove their
  Contact and anonymise the relationships and history entries that name
  it, so the property keeps dates and roles without the person (Open
  questions).
- **`shown_for` is not access control** (§6), and nothing in this ADR
  hides data by type.
- **The household composite** (§4) runs as the member through the normal
  composite path: object permissions, validation and audit as for three
  separate creates.

### 12. Devices and offline

The five objects sync to replicas like other engine objects, subject to
the member's access. Creating an individual, a property and its first
relationship works offline as one composite. Lookup filters with
`$record` and `TODAY` (E1, E2) evaluate on the replica with the device's
date in the workspace's time zone, and the server checks them again on
sync. Auto-numbered names (E4) from offline creates are provisional until
the server numbers them.

### 13. Delivery slices

1. **Engine additions** E1 to E5, each alone.
2. **Contacts' new target model**: the manifest with Account, Contact and
   Account contact dormant, replacing Person and Organisation; the
   migration mapping and the compatibility layer of §8; E6 for their
   related lists.
3. **Field Service's Property and Property contact**, the §5 lookups, and
   the dependency on Contacts. Workspaces whose Contacts objects are not
   in service keep the text fields (§10).
4. **Guided create** (the guided create ADR, issue #387): New individual,
   New request through the customer, property and work steps, and the End
   action.
5. **Sales**: opportunity account and lead conversion on the new model.

## Alternatives considered

- **Keep Person and Organisation, with one "customer" field that accepts
  either** (Dynamics' Customer field). Simpler now, but it cannot say who
  pays separately from who is served, or that a person has roles in
  several organisations, and every report must handle two kinds of
  customer.
- **One party object for people and organisations** (Odoo's partner).
  One table and one picker, but people and organisations need different
  fields, a party relating to a party is a harder model to explain, and it
  is unfamiliar to Salesforce-trained administrators.
- **Person Accounts** (Salesforce): an account that is also a contact.
  It saves a record per individual but makes every query and integration
  handle a dual object. The household composite (§4) gives members the
  same single step.
- **Linking jobs to the property contact rather than to an account.**
  Discussed and rejected: a job outlives a tenancy (the leak case), so the
  client must be able to change while the reporter stays.

## Consequences

- One relationship pattern, with roles and dates, for accounts and
  properties, and the history of who was where.
- Who we serve and who pays are separate from the start, ready for quotes
  and invoices.
- ADR 0035's delivered slices 2 to 4 change before cutover; no live data
  moves, but the migration's tests and acceptance runs are redone.
- Field Service depends on Contacts, and requests and jobs carry both
  text fields and lookups until the matching change retires the text.
- An individual customer is three records underneath, hidden behind one
  step.
- Six engine additions, all reusable, and a first step towards record
  types.

## Open questions

Names and values not agreed in discussion, to confirm in review:

- The API names and prefixes in §1, and keeping `org` and `per` for
  Account and Contact.
- Account's type values and their pt-PT labels: Consumer (Particular),
  Business (Empresa), Billing (Faturação).
- The role values on Account contact and Property contact, and whether
  workspaces may add their own values to a plugin's picklist (today only
  the plugin may change them).
- Whether Property contact's field is labelled Role (single) or Roles
  (several, as Salesforce's), given it now relates an account.
- Field labels in §2 and §5, notably Client (Cliente) for the job's
  account and Reported by (Comunicado por).

Design questions:

- Whether Property and Property contact belong in Contacts from the
  start, so Sales can use properties without Field Service.
- Whether a household account's name should follow its primary contact
  when the person is renamed.
- Whether a person may be the primary contact of more than one account.
- Erasing a person (a right under data protection law) across contacts,
  relationships and field history, which ADR 0038 leaves for later.
