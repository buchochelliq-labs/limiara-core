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

Decided in review (2026-12-13):

- Take Salesforce's learnings wherever they fit. §3 maps each object to
  its Salesforce counterpart and lists where this design follows it and
  the few places it deliberately differs.
- Property has a required Type, as Salesforce's Location has a required
  Location Type (§2).
- The names, prefixes, values and labels in §1, §2 and §6 are confirmed as
  written, in English and pt-PT. Property contact's field is labelled Role
  and takes several values.
- A property may have several **Property points** (Pontos do imóvel): an
  entrance, a gate, a key safe, a meter. Each has a Type that decides its
  fields, as a Salesforce record type would, and may hold a `what3words`
  field named for exactly what it is (§2).
- Property point's type values and labels in §2 are confirmed as
  written, in English and pt-PT.
- Property, Property contact and Property point belong to Contacts, not
  Field Service, so Sales can use properties without Field Service (§1).
- A person may be the primary contact of more than one account and more
  than one property (§4).
- Erasing a person anonymises them rather than deleting every trace: the
  records keep that there was a person, without who they were (§12). The
  record an erased person leaves is named "Erased person" (Pessoa
  apagada).
- A household account's name follows its members, first names included
  ("Ana & João Silva"), until a member renames it by hand (§5).
- A person whose name is not known can still be recorded, named by their
  role, such as Occupant or Homeowner (§5).
- Property contact gains the role Homeowner (Proprietário residente), an
  owner who lives there, beside Owner (§2).
- The labels Name follows members (Nome segue os membros), Name unknown
  (Nome desconhecido) and "Don't know their name" (Não sei o nome) are
  confirmed.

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
| `platform.contacts:property` | Property / Properties | Imóvel / Imóveis | `prp` | Contacts |
| `platform.contacts:property_contact` | Property contact / Property contacts | Contacto do imóvel / Contactos do imóvel | `pct` | Contacts |
| `platform.contacts:property_point` | Property point / Property points | Ponto do imóvel / Pontos do imóvel | `ppt` | Contacts |

- Account and Contact keep the prefixes `org` and `per` that ADR 0035 §1
  gives Organisation and Person, so every public id the typed store has
  issued stays valid after migration (§9).
- All six belong to Contacts, which already owns people and
  organisations. Places are customer data as much as people are: Sales
  can relate an opportunity's account to its properties without Field
  Service installed, and Field Service only adds lookups to them (§11).
- All six use `read_write` sharing to start, as ADR 0035 §1 does, and
  track history.

### 2. Fields

API names are `<namespace>:<name>` as usual; the standard fields of
ADR 0014 (name, owner, created and updated stamps) are not repeated.

**Account**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `type` | Type / Tipo | picklist, required | Consumer (Particular), Business (Empresa), Billing (Faturação); history tracked |
| `parent_account` | Parent account / Conta principal | lookup to Account | no cycles (§8, E3); history tracked |
| `primary_contact` | Primary contact / Contacto principal | lookup to Contact | limited to contacts with a current Account contact on this account (§4); history tracked |
| `email` | Email / Email | email | `personal` |
| `telephone` | Telephone / Telefone | phone | `personal` |
| `tax_number` | Tax number / NIF | text, `max_length` 20 | `personal`; purpose "Invoice the account" |
| `billing_address` | Billing address / Morada de faturação | address | `personal`; purpose "Invoice the account" |
| `website` | Website / Site | url | shown for Business (§7) |
| `invoice_email` | Invoice email / Email para faturas | email | `personal`; shown for Billing (§7) |
| `name_follows_members` | Name follows members / Nome segue os membros | boolean | default on for accounts made by New individual; shown for Consumer (§7); turned off when a member edits the name (§5) |

There is no Service type: the place the service happens is the Property.

**Contact**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `first_name`, `last_name` | First name, Last name / Nome próprio, Apelido | text | name composed from them (ADR 0035 G17); last name required unless the name is unknown |
| `name_unknown` | Name unknown / Nome desconhecido | boolean | when on, first and last name are empty and the contact is named by its role (§5); cleared when a member types a name |
| `email` | Email / Email | email | `personal`, indexed |
| `telephone` | Telephone / Telefone | phone | `personal` |
| `mobile` | Mobile / Telemóvel | phone | `personal` |
| `tags` | Tags / Etiquetas | text list | as ADR 0035 G7 |
| `account` | Account / Conta | lookup to Account | the contact's main account, as Salesforce's `Contact.AccountId`; history tracked |

A contact's **Account** is its direct relationship. Every other account
the contact relates to is an indirect Account contact. The direct
relationship also exists as an Account contact marked direct, kept in step
with the field (§4), so related lists and reports see all of a contact's
accounts in one place, as Salesforce's Contacts to Multiple Accounts does.

**Account contact**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `account` | Account / Conta | lookup to Account, required | `delete_behaviour = "restrict"` |
| `contact` | Contact / Contacto | lookup to Contact, required | `delete_behaviour = "restrict"` |
| `roles` | Roles / Funções | multi-picklist | Household member (Membro do agregado), Employee (Funcionário), Decision maker (Decisor), Billing contact (Contacto de faturação), Site manager (Responsável no local) |
| `job_title` | Job title / Cargo | text | |
| `is_direct` | Direct / Direto | boolean, read-only to members | set by Contacts on the relationship that mirrors the contact's Account field (§4) |
| `start_date` | Start date / Data de início | date | |
| `end_date` | End date / Data de fim | date | not before the start date (validation rule) |

**Property**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| standard `name` | Name / Nome | text | defaults to the address's first line in the wizard; a member may name it ("Flat 3B") |
| `address` | Address / Morada | address, required | `personal`; purpose "Know where the work is done" |
| `type` | Type / Tipo | picklist, required, extensible (E7) | House (Moradia), Flat (Apartamento), Commercial unit (Espaço comercial), Building (Edifício); workspaces add their own, as each Salesforce organisation sets its Location Type values; history tracked |
| `parent_property` | Parent property / Imóvel principal | lookup to Property | a building for its flats, as Salesforce's parent location; no cycles (E3) |
| `primary_contact` | Primary contact / Contacto principal | lookup to Contact | limited to contacts named on a current Property contact of this property (§4); history tracked |
| `access_notes` | Access notes / Notas de acesso | long text | `personal`; purpose "Get into the property for the work" |

**Property contact**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `property` | Property / Imóvel | lookup to Property, required | `delete_behaviour = "restrict"` |
| `account` | Account / Conta | lookup to Account | `delete_behaviour = "restrict"`; required unless a contact is named (validation rule) |
| `contact` | Contact / Contacto | lookup to Contact | the person at that account for this property, such as a letting agent's property manager, or on their own for a person whose name is unknown (§5) |
| `roles` | Role / Função | multi-picklist | Homeowner (Proprietário residente), Owner (Proprietário), Tenant (Inquilino), Occupant (Ocupante), Managing agent (Gestor do imóvel) |
| `start_date`, `end_date` | Start date, End date / Data de início, Data de fim | date | as on Account contact |

**Property point**

| Field | Label (EN / pt-PT) | Type | Notes |
| --- | --- | --- | --- |
| `property` | Property / Imóvel | lookup to Property, required | `delete_behaviour = "restrict"` |
| `type` | Type / Tipo | picklist, required, extensible (E7) | Main entrance (Entrada principal), Side gate (Portão lateral), Parking (Estacionamento), Key safe (Cofre de chaves), Meter (Contador), Other (Outro); decides which fields show (§7) |
| standard `name` | Name / Nome | text | defaults to the type's label; a member may name it ("Back gate on Rua do Sol") |
| `location` | Location / Localização | location (E9) | `personal`; from the phone's own position on site or a pin the member places, never from a map provider (ADR 0046 §4.4) |
| `what3words` | what3words / what3words | text, `max_length` 120 | `personal`; checked as `///word.word.word` in any language; offers **Open in what3words** (`w3w.co`), a plain link with no key or API |
| `notes` | Notes / Notas | long text | `personal`; never in search or the OS index |
| `access_code` | Access code / Código de acesso | text | `sensitive`; purpose "Get into the property for the work"; shown for Key safe and Side gate |
| `meter_number` | Meter number / Número do contador | text | shown for Meter |

A visit may name the point to go to (§6), so the technician goes to the
side gate rather than the front door. The property's own address keeps
its main position. A point's type works as a record type would: it
decides which fields show, and record types (#195) take it over when they
come. Converting what3words to coordinates needs what3words' API or
licensed SDK and is not part of this design.

A Property contact names an account, not only a person: Ana as a tenant is
her household account (§5), a letting agent is its business account, and
the optional contact says which of the agent's people deals with this
property. `delete_behaviour = "restrict"` keeps relationships from being
cleared silently: an account with relationships is archived, not deleted.

### 3. Learning from Salesforce

Salesforce has solved each part of this before, across its core objects,
Field Service and its industry clouds. This design follows it except where
noted. The core and Field Service rows were checked against Salesforce's
object reference (AccountContactRelation, Location, AssociatedLocation,
WorkOrder and ServiceAppointment) on 2026-12-13. The household rows come
from Salesforce's nonprofit and financial services products and were not
checked against their documentation.

| Here | Salesforce | What is taken from it |
| --- | --- | --- |
| Account, with Type and Parent account | Account, with record types (industry clouds) and `ParentId` | Types for consumer, business and billing accounts; the account hierarchy, with billing accounts under the account they bill for |
| Contact, with Account | Contact, with `AccountId` | A contact's main account is a field on the contact |
| Account contact, with Direct, Roles and dates | AccountContactRelation (`IsDirect`, `Roles`, `StartDate`, `EndDate`, `IsActive`) | Contacts related to several accounts, with roles and dates. `IsDirect` marks the contact's primary account, is set by Salesforce rather than written, and a change of the contact's account creates or edits the relationship; the same here. Salesforce's role values are sales roles (Decision Maker, Economic Buyer, Influencer and others); the values here suit customers and households |
| Household account for an individual (§5) | The household account model of Salesforce's nonprofit and financial services products | One account per household, created with its first member, named after them |
| Property, with Type and Parent property | Field Service Location, with a required `LocationType`, `ParentLocationId`, a read-only `RootLocationId` and a hierarchy level | A place as a record of its own, with a type whose values the workspace may extend; a building above its flats |
| Property contact | Field Service AssociatedLocation: an account linked to a location, with `ActiveFrom` and `ActiveTo` and an auto-numbered name | Accounts related to a place, with dates and an auto-numbered name (E4). Salesforce's `Type` is an address type (Bill To, Ship To) and it has no contact; here the role says how the account relates to the place (Owner, Tenant) and a contact may be named |
| Request: Reported by, Account | Case: `ContactId`, `AccountId` | Who reported it and for which account |
| Job: Client, Property | Work Order: `AccountId`, `LocationId` | Who the work is for and where |
| Property point, with Type | Field Service child locations (a location's `ParentLocationId`, with a `LocationType`) and the Energy & Utilities service point | Several typed points at one place; here a small object of its own rather than a child property, because a gate has no tenants or relationship history |
| Visit: On-site contact, own address | Service Appointment: `ContactId`, taken from its parent and editable, and its own address, inherited from its parent work order | Who will be there; the visit keeps its own copy of the address (§6) |
| Primary contact on an account | The primary contact of a household account | One named person, as a lookup to Contact |

Where this design deliberately differs:

- **Current is decided by the dates alone.** Salesforce has an `IsActive`
  checkbox beside the dates, set by hand and `false` by default, so the
  two can disagree. Here a
  relationship is current when its dates say so (§4).
- **No Person Accounts.** Salesforce's Person Account is an account that
  is also a contact, which every query and integration then has to treat
  specially. Household accounts (§5) give members the same single step.
- **Fields by type before record types.** Salesforce's industry clouds
  use record types; this design starts with `shown_for` (§7) and takes
  record types (#195) later.
- **Relationship roles are workspace-editable**, as in Salesforce, where
  administrators edit the Roles picklist. That needs an engine addition
  (E7), since workspaces cannot yet add values to a plugin's picklist.

### 4. Relationships over time, and primaries

Account contact and Property contact are both relationships with dates:

- **Current** means the start date is empty or not after today, and the
  end date is empty or not before today. Nothing is deleted when a
  relationship ends: setting its end date ends it, and the record and its
  history stay. Lists, related lists and lookups default to current
  relationships; an "All, including ended" view shows the rest.
- **One primary at a time.** Property and Account each hold a
  `primary_contact` lookup to a Contact, so the picker shows people by
  name. A lookup filter limits it to contacts with a current relationship
  to the record being edited: a current Account contact on this account,
  or a current Property contact on this property that names the contact.
  That needs lookup filters that refer to the record being edited and
  look through a relationship object (§8, E1). Because it is one field,
  there cannot be two primaries, and its field history is the history of
  who was primary when.
- **One person may be primary in many places.** Nothing limits how many
  accounts or properties name the same contact as primary: a landlord can
  be the primary contact of each of their properties, and a bookkeeper of
  several client accounts.
- **The direct relationship follows the contact's Account.** Setting a
  contact's Account creates an Account contact marked direct; changing it
  makes the previous one indirect (keeping its roles and dates, as
  Salesforce does) and makes or marks the new one direct. Contacts
  declares this as automations (ADR 0022); making the previous
  relationship indirect needs the automation to reach the record through
  the lookup's previous value (E8). Members cannot set `is_direct`
  themselves.
- **A primary that has ended stays set** until someone changes it: the
  date passing changes no data. Pages and cards show it as ended, and
  ending a primary relationship through the platform's End action asks
  for the next primary (the guided create ADR designs that action).
- **Who was there on a date** is a query on the relationship's dates,
  so a job's history page can show who lived at the property when it was
  reported and when it was done.

### 5. Individuals: household accounts

A one-person business logging "Ana, leaking boiler" should not have to
make an account and a contact. As in Salesforce's household account
model, the individual's household is an account:

- **New individual** creates, in one composite (ADR 0023), a Consumer
  account named after the person and a Contact whose Account is that
  household, which makes their direct Account contact (§4) with the role
  Household member; the person is the account's primary contact. On a device it
  runs on the replica like any composite and syncs with the queue.
- Members see one step, "Who is the customer?", which either picks an
  existing account or contact or makes a new individual or business. The
  guided create ADR designs that step; this ADR fixes what it creates.
- **The household's name follows its members**, as in Salesforce's
  household naming, while `name_follows_members` is on: from the first
  and last names of its current Household members, in the order they
  joined, with members who share a last name grouped under it: "Ana
  Silva", "Ana & João Silva", "Ana Silva & João Costa", "Ana, João & Rita
  Silva". It is recomputed when a Household member relationship starts or
  ends or a member's first or last name changes (E10). Members whose name is unknown or erased are left out;
  with none left, the name stays as it was. A member who edits the name
  by hand turns `name_follows_members` off, and may turn it back on.
- **A person whose name is not known** ("the occupant of 3B") can be
  recorded without one. "Don't know their name" in New individual makes
  a Contact with `name_unknown` on, named by the role chosen for them:
  a Property contact role (Occupant, Homeowner, Owner, Tenant, Managing
  agent) or an
  Account contact role, in the workspace's language ("Occupant",
  "Ocupante"). Search and related lists show it beside its relationships,
  so two occupants of different properties are told apart by their
  property. No household account is made: the Property contact names
  the contact alone. Typing a name later clears `name_unknown`, and the
  member may then make the household (New individual on an existing
  contact).
- A contact may exist without an account (for example a supplier's
  engineer logged against a visit); nothing creates an account for them
  unless a member asks.

### 6. Who is who on the work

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
| Visit | `property_point` | Property point / Ponto do imóvel | Property point | where to go at the property; limited to the points of the visit's property (E1) |

- **Reported by stays.** If Ana reports a leak in 2024 and it is fixed in
  2025 when João lives there, the request still says Ana reported it.
- **The client may change.** When Ana's tenancy ends and João's begins,
  the job's client moves to João's account. The field's history says it
  was Ana's account until that date. Ending a property relationship that
  is the client of open jobs offers to move them to the new primary; it
  never moves them silently (the End action, guided create ADR).
- **The on-site contact is per visit.** New visits default it to the
  property's primary contact as it is on the visit's date (from the
  field's history when the visit is not today). The member may change it. The default is filled in
  by whatever creates the visit (the wizard, a quick action); the engine
  has no field defaults computed from related records.
- **The property holds the address; the visit keeps a copy.** Requests
  and jobs show the property's address once a property is set, and keep
  their own address fields only while workspaces move over (§11). A
  visit keeps its own address, copied from the property when the visit is
  made, as Salesforce's Service Appointment keeps its own address
  inherited from its work order: routing, the calendar
  and offline work read it directly, and correcting a property's address
  later does not rewrite where past visits took place. A member may
  update an upcoming visit's copy from the property.

### 7. Fields shown for some types

Account's and Property point's types need different fields. Record types (#195) would give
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

### 8. Engine additions

Each is domain-neutral, serves every object, and ships with both stores,
the API, the device replica and conformance tests.

| # | Addition | Why here |
| --- | --- | --- |
| E1 | **Lookup filters that refer to the record being edited, through a relationship object.** A filter may compare a field with one of the record being edited (`$record.id`), and may require a matching record of a relationship object (the target is a contact named on a current Property contact whose property is `$record.id`). On a new record not yet saved, `$record.id` matches nothing. The check runs as the member, so it only finds relationships the member can read. It is written as a semi-join in the query language (ADR 0019), as in SOQL, one level deep: `id IN (SELECT contacts:contact FROM contacts:property_contact WHERE contacts:property = $record.id)`. | One primary at a time (§4). Today a filter can reference only the target (ADR 0028). |
| E2 | **Current-relationship filters.** `TODAY` in lookup filters and list views (`(start_date = null OR start_date <= TODAY) AND (end_date = null OR end_date >= TODAY)`, so a relationship without dates, as the migration makes (§9), is current), evaluated in the workspace's time zone. It is the `workspace.time_zone` setting (`GET` and `PUT /objects/workspace-settings`), an IANA name administrators choose; until one is chosen the system's time zone is used, the server's on the server and the device's on a device. | Current relationships (§4). |
| E3 | **Hierarchy lookups.** A lookup to its own object may declare `hierarchy = true`; a write that would make a cycle is refused with `records.hierarchy_cycle`, and depth is limited to 10. | Parent account. |
| E4 | **Auto-numbered names.** An object may declare `name_auto = { prefix = "PC-", digits = 6 }`; the engine names each record from a per-object sequence and refuses writes to the name. Devices number offline records from their own range (ADR 0031) and the server renames them on sync. It is `name_auto` on an object, set by `PATCH /objects/{api_name}` or a plugin's manifest; a write to the name answers `objects.name_numbered`, and a device's provisional name has `~` before its own count (`PC-~000001`). | Account contact and Property contact have no natural name. A name composed from the two lookups' names would show a record's name to a member who cannot read that record, so it is not used. |
| E5 | **`shown_for`** (§7): `shown_for = { field, values }` on a field, from a plugin's manifest or the field API (`PATCH /objects/{api_name}/fields/{field}`); an invalid one answers `objects.shown_for_invalid`, and a picklist another field is shown for is not deleted (`objects.field_in_use`). | Account types. |
| E6 | **Related lists through relationship objects** (#390): the account page lists its contacts through Account contact, showing the contact's fields beside the relationship's roles and dates; the same for a contact's accounts and a property's accounts. | Without it a member sees relationship records, not people. |
| E7 | **Workspace values on a plugin's picklist.** A plugin may mark a picklist `extensible`; administrators with `objects.manage` (or the object's `customise`) may then add, relabel, reorder and deactivate their own values beside the plugin's, which they may deactivate but not remove. Built as `extensible = true` on a manifest's picklist; the workspace sends the whole list to `PATCH /objects/{api_name}/fields/{field}`, the plugin's values first and unchanged but for `active`, then its own, each starting with `custom:` and never the default (`objects.options_invalid` otherwise), and the engine marks its values `workspace`. A manifest's values never start with `custom:`, so upgrades never meet the workspace's; they keep its values and deactivations. | Relationship roles (§3), as Salesforce lets administrators edit Roles, and Property's type (§2). |
| E8 | **The previous value of a lookup in automations.** An `update_related` action may reach the record a lookup pointed to before the change (`PRIORVALUE` of the lookup). | Keeping the direct relationship in step (§4). |
| E9 | **A location field type**: latitude and longitude as one field, range-checked, with the address field's masking (a location the member cannot read is masked whole) and its Open in Maps and Directions actions. | Property point (§2). The address field holds coordinates only as part of an address. |
| E10 | **Composed text from related records.** An automation may set a text field from two fields of the related records matched by a filter, in a declared order: records sharing the second field's value are grouped, each group reads as its first-field values joined then the shared value, and groups are joined in the same way ("Ana & João Silva", "Ana Silva & João Costa"), limited to 10 records and the field's length. It runs as the system, and only while a declared boolean on the record is on. It is the `compose_text` action: an after-save automation on Account contact sets the account its relationship names (and, with `previous`, the one it named before), one on Contact the account its Account lookup names when a first or last name changes, and a before-save one on Account composes the name when `name_follows_members` is turned back on. | Household names (§5). |

Related-to traversal in queries and the guided create wizard are designed
in the guided create ADR, not here.

### 9. Changes to ADR 0035

ADR 0035's migration copies Contacts' typed store into engine objects and
keeps the v1 API as a compatibility layer. Its target changes; its method
does not (dry run, copy, catch-up, verification, rollback, cutover):

- **Person becomes Contact** (`platform.contacts:contact`, prefix `per`),
  with the same fields and the name split of G17. Mobile is new and empty.
- **Organisation becomes Account** (`platform.contacts:account`, prefix
  `org`) of type Business, with its email and telephone.
- **A person's organisation becomes the contact's Account**, with its
  direct Account contact: current, no roles, no start date. A person
  without an organisation gets no account; the migration does not invent
  households.
- **The dormant objects are replaced.** ADR 0035 slice 2 installed
  `person` and `organisation` dormant and empty in every workspace. A
  manifest upgrade retires them and installs the three new dormant
  objects; none of them has ever held records, which the upgrade checks
  and refuses otherwise.
- **The v1 compatibility layer** maps v1 people to contacts and v1
  organisations to accounts of every type. A v1 person's `organisation`
  is the contact's Account, read and written directly, so the direct
  relationship follows as for any change (§4). Accounts of other types
  appear in v1 as organisations; v1 clients cannot see types, indirect
  relationships or dates, and the v1 API is deprecated as ADR 0035 §3
  planned.
- **Activities' allowlists** (ADR 0035 §7) name Contact in *Who* and
  Contact and Account in *Related to*, added at cutover as planned.
- Delivered work this changes: the slice 2 manifest, the migration tool's
  mapping (slice 3), and the compatibility layer (slice 4). The engine
  gaps of slice 1 are unaffected.

### 10. Changes to ADR 0037 (Sales)

- An opportunity's account is a lookup to Account; its contact roles
  (ADR 0037 §6) name Contacts.
- Lead conversion (#389) creates or matches an Account (Business when the
  lead has a company, otherwise a new individual as in §5) and a Contact
  whose Account it is, then the opportunity, as Salesforce's lead
  conversion does.

### 11. Changes to ADR 0041 (Field Service)

- Field Service gains the lookups of §6 to Contacts' Account, Contact,
  Property and Property point (§1, §2), and depends on Contacts. Its `client_name` and
  `client_phone` text fields and the address fields on requests and jobs
  stay while workspaces move over (visits keep theirs, §6): before a workspace's Contacts
  objects are in service the wizard fills the text fields as today, and
  afterwards it fills the lookups. A later change offers to match
  existing requests and jobs to accounts and properties, and then retires
  the text fields (values kept, as the engine retires fields).
- The Jobs app's cards and reports that show `client_name` move to the
  client account's name.
- Until then the cards and On my way's message read the interim customer's
  name and number first, and a visit without an address reads its job's
  (ADR 0041 §8, Field Service 0.1.16). They read and copy nothing, so this
  model has no values of theirs to move: it changes the paths the manifest
  names, and a visit then keeps its own copy of the address (§6).
- Interim (2026-12-21): until this model lands, a request has a related-to
  Customer over ADR 0035's Person and Organisation, which New request's
  customer step sets. The upgrade that brings this model moves each
  stored value to the request's Reported by (a person, as the same id on
  Contact, with Account set to that contact's Account) or Account (an
  organisation, as the same id), then retires Customer. Workspaces where
  Person and Organisation are in service hold records by then, so §9's
  replacement migrates them rather than refusing (docs/roadmap/README.md).

### 12. Permissions, personal data and security

- **No new permissions.** The six objects use object permissions per
  role and record sharing like any other. Reading a relationship does not
  give access to the records it links: a member who can read a Property
  contact but not its account sees the account's id and not its name,
  because the engine leaves out names of targets the reader cannot read
  (`related`, docs/api/objects.md). This is why relationship names are
  auto-numbered (E4) rather than composed from the linked records' names.
- **Household names show members' names**, as a household named after
  its first member already does. Names are `internal` (below): a member
  who can read the account but not a member contact sees that person's
  first and last name in the account's name and nothing else of the
  contact. Unknown and erased members are never part of it.
- **Personal data.** Contact details, tax numbers, billing addresses,
  property addresses and access notes are classified `personal` with
  purposes, so ADR 0038's masking, revealing and exports apply. A
  property's address is personal data because it says where someone
  lives. Names stay `internal`, as ADR 0038 §2 decided for Contacts.
- **Access notes** can hold key-safe codes and alarm details. They are
  `personal`, never in search, never sent to the OS index or the
  assistant bridge's summaries (ADR 0034 §7), and an administrator may
  raise them to `sensitive`.
- **Property points can say how to get in.** A point's location and
  what3words say where a home's gate is, so they are `personal`; a key
  safe or gate code is `sensitive` (ADR 0038 §1), so only members granted
  `data.sensitive.read` see it, masked otherwise, and it is never sent to
  search, the OS index or the assistant bridge. Points' locations come
  only from the phone or the member, never from a map provider.
- **History is personal data too, and erasure anonymises.** Who lived at
  a property and when is kept in relationship records and field history.
  Erasing a person (a right under data protection law) keeps that there
  was a person and removes who they were:
  - their Contact stays as a placeholder named "Erased person" (Pessoa
    apagada), with every other field cleared, so relationships, visits
    and opportunities that point at it still hold together;
  - their Account contacts and Property contacts keep roles and dates,
    so a property's history reads "a tenant, March 2024 to June 2026";
  - field history entries that hold their values (names, emails, phone
    numbers, a primary-contact change naming them) are redacted, and the
    entry keeps who changed it and when;
  - a household account (§5) whose only member is erased is anonymised
    the same way; one with other members drops the erased person's name if
    its name follows its members, and is listed for review if a member
    named it by hand;
  - free text that mentions them (notes, access notes, descriptions)
    cannot be found reliably, so erasure lists those records for an
    administrator to review rather than claiming it caught them;
  - records the law requires to be kept, such as invoices with a tax
    number, are left as they are and the erasure records why.
  ADR 0038 is extended to design the mechanics (who may erase, the audit
  entry, the device replicas) before slice 2 is in service; this ADR fixes
  only the outcome.
- **Lookup filters through relationships run as the member** (E1), so a
  primary-contact picker never reveals that a relationship the member
  cannot read exists. `is_direct` is set only by Contacts' automations.
- **The visit's copy of the address** is classified and purposed like
  the property's, and erasure (Open questions) must reach it.
- **`shown_for` is not access control** (§7), and nothing in this ADR
  hides data by type.
- **The household composite** (§5) runs as the member through the normal
  composite path: object permissions, validation and audit as for three
  separate creates.

### 13. Devices and offline

The five objects sync to replicas like other engine objects, subject to
the member's access. Creating an individual, a property and its first
relationship works offline as one composite. Lookup filters with
references to the record being edited and `TODAY` (E1, E2) evaluate on the replica with the device's
date in the workspace's time zone, and the server checks them again on
sync. Auto-numbered names (E4) from offline creates are provisional until
the server numbers them.

### 14. Delivery slices

1. **Engine additions** E1 to E5, E7, E8 and E10, each alone (E9 with slice 3).
2. **Contacts' new target model**: the manifest with Account, Contact and
   Account contact dormant, replacing Person and Organisation, with the
   direct-relationship automations; the migration mapping and the
   compatibility layer of §9; E6 for their related lists.
3. **Contacts' Property, Property contact and Property point** (with
   E9), then Field Service's §6 lookups and its dependency on Contacts. Workspaces whose Contacts objects are not
   in service keep the text fields (§11).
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
  handle a dual object. The household composite (§5) gives members the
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
- Nine engine additions, all reusable, and a first step towards record
  types.
- Administrators who know Salesforce find the same shapes: accounts and
  their hierarchy, contacts with a main account and further relationships,
  places with the accounts related to them, and work orders and
  appointments that name who and where.

## Open questions

None. Every name, value and label in this ADR has been agreed in
discussion or review.
