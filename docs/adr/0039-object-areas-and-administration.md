# 0039: Object areas and administration

## Status

Proposed (2026-12-03). Builds on ADR 0015 (metadata-driven objects and
plugin namespaces), ADR 0016 (sharing), ADR 0033 §2 (plugin-declared
objects, install and upgrade), ADR 0035 G5 (field permissions) and G10
(customising one object), and ADR 0038 (personal data protection).

Decided by the product owner before design (2026-12-03):

- Access can be granted on a named set of objects, an **area**, as well
  as on one object. "Group" is kept for sets of members (public groups,
  #157).
- An area grant carries every object flag, and adds to the object's own
  grant. Areas are flat. An object may be in several areas.
- Every plugin gets an area holding all of its objects, kept in step on
  upgrade; a plugin may declare narrower areas of its own objects. Plugin
  areas are fixed. Administrators make workspace areas.
- Access is never granted on a namespace: namespaces say who owns an
  object, areas say who may use it.
- Areas are not navigation: which objects a member sees in a menu is a
  separate, presentational choice.
- `objects.manage` is split by duty: schema, security and data
  governance.
- An area grant can delegate administration of the area, under rules that
  stop anyone granting more than they hold.
- Changes that lower protection need a second administrator's approval;
  changes that raise it apply at once.
- Administration can be held for a limited time, on request, with a
  break-glass path.
- Plugins may offer role templates, which grant nothing until a workspace
  adopts them.
- After a security review of the draft: a field filled from another
  field's value inherits that field's protection; each change a plugin upgrade
  makes that widens access is a request; a workspace with one administrator gets
  its lowering changes after a 24-hour notified delay, or may force one
  through at once after re-authenticating, logged and notified.
- Every change and attempt is written to an append-only security log,
  for auditability: every event, the 24-hour path's included; every
  change carries a reason; and each entry names who did it and, where
  there is more than one administrator, who reviewed and authorised it.
- Moving metadata changes between environments ("solutions") and tags for
  organising objects are later work, and neither ever grants access.

## Context

Access to an object's records and metadata is granted per role and per
object (`object_permissions`: `read`, `create`, `edit`, `delete`,
`view_all`, `modify_all`, and G10's `customise`). Everything else that
touches objects needs `objects.manage`, one workspace-wide permission that
covers creating objects and fields, granting roles access, setting field
read and write permissions (G5) and, with ADR 0038, classifying and
encrypting fields.

That leaves two levels and nothing between them:

- Granting a role access to a set of related objects means granting each
  one, and repeating it for every object added later. A plugin with ten
  objects needs ten grants per role, and an upgrade that adds an eleventh
  is not granted to anyone.
- A member who should administer one part of the workspace (Contacts'
  objects, say) either gets `customise` on each object, which excludes
  everything security-related, or `objects.manage`, which covers every
  object and every duty. Contacts works around this today with its own
  `contacts.settings.manage`, a rule no other object has.
- Whoever builds the schema also decides who sees it, and can lower any
  protection alone, at once, with only the audit trail to show for it.

Salesforce covers the same ground with permission sets and permission set
groups, delegated administration over listed objects, and "Customize
Application" and "Modify All Data" as broad permissions. Limiara keeps
roles as the one place permissions are held and adds the missing middle:
areas, duties and delegation, with approval where protection is lowered.

## Decision

### 1. Areas

An area is a named, flat set of objects in a workspace.

- It has an `api_name`, a label, a description, an origin (`plugin` or
  `workspace`) and a version. Workspace areas are named `custom:<name>`,
  plugin areas `<namespace>:<name>`; `all` is reserved, compared in
  lower case, and a manifest declaring it is refused.
- An object may be in up to 20 areas; a workspace may have up to 200
  areas. An area holds objects only, never other areas.
- **Plugin areas.** Every plugin with objects has the automatic area
  `<namespace>:all` (Contacts: `platform.contacts:all`, holding People and
  Organisations), which always holds exactly the plugin's objects. A
  manifest may declare narrower areas, each naming only objects the same
  plugin declares (`[[areas]]` with `name`, `label`, `objects`). Plugin
  areas change only with the plugin; administrators cannot add or remove
  their objects.
- **Workspace areas.** Administrators with `objects.security.manage` (§3)
  create, rename and delete workspace areas and choose their objects, any
  object of the workspace, plugin objects included.
- There is no implicit area of all objects, and no grant on a namespace:
  every way to widen access is a named area someone chose.
- Deleting an area removes its grants, refuses its pending requests and
  ends elevations scoped to it. Deleting an object removes it from its
  areas.
- Areas are metadata: versioned, audited, published as events
  (`platform.objects.area-created.v1`, `-updated.v1`, `-deleted.v1`,
  carrying ids and versions only) and moving the workspace metadata
  version so devices refetch definitions.

### 2. Area grants

A role's grant on an area has the same flags as an object grant, plus
`administer` (§4).

- A member's access to an object is the union of every flag their roles
  hold on the object and on every area the object is in. Grants only add:
  to keep a role out of one object, take it out of the area or use a
  narrower area.
- Record sharing (ADR 0016), field permissions (G5), the masters of
  detail objects (ADR 0025) and data classification (ADR 0038) apply on
  top, unchanged. An area grant decides object access, nothing more.
- The engine computes effective flags once per caller, as it does now
  (`ObjectAccess`); every path that reads object access (records,
  queries, reports, search, related lists, the assistant, replicas) gets
  the union without change. Devices receive effective flags, never areas.
- The Object Manager shows, for each object and role, the effective
  access and where each flag comes from.

### 3. Duties

`objects.manage` is split into three kernel permissions:

| Permission | Covers |
| --- | --- |
| `objects.schema.manage` | Objects and their settings; fields; validation rules; quick actions; automations; layouts and record pages |
| `objects.security.manage` | Object and area grants; workspace areas and their objects; sharing settings; field read and write permissions (G5) |
| `data.governance.manage` | A field's classification, purpose, retention and `encrypted` flag (ADR 0038 §2) |

- Roles holding `objects.manage` are granted all three when this ships,
  so nothing changes for them. `objects.manage` remains accepted as
  implying all three until the 0.3 contract, then leaves the catalog.
- G10's `customise` stays a per-object (or per-area) flag; it covers the
  schema duty's work on that object only, as today. Granting `customise`
  hands out schema authority, so only holders of the workspace-wide
  `objects.security.manage` grant it.
- Each object setting belongs to exactly one duty; the delivery of slice 1
  lists them all in `docs/api/objects.md`. Sharing defaults, sharing rules
  and a master-detail relationship's existence are security settings.
- Every check that names `objects.manage` today names one duty instead.
  ADR 0038's "classifying needs `objects.manage`" becomes
  `data.governance.manage`.

### 4. Delegated administration

An area grant's `administer` flag names one or more duties (`schema`,
`security`, `governance`). Its holders have those duties on the area's
objects only.

- **Schema** on an area: what `objects.schema.manage` allows, for the
  area's objects. A new object they create joins an area they administer
  (they choose which), so they keep administering what they made.
- **Security** on an area: grant roles access to the area's objects and to
  the area itself, and set field permissions on its objects.
- **Governance** on an area: classify the area's fields.

No-escalation rules, checked by the engine on every change:

- A delegated administrator never grants a flag they do not hold
  themselves on that object through an object or area grant (flags that
  come from workspace permissions such as `records.modify_all` do not
  count), and never grants `administer` or `customise`: only holders of
  the workspace-wide `objects.security.manage` do.
- They never change grants of a role they hold, or of a role they can
  assign themselves or be assigned to by someone they administer for.
- A field permission they set names only a permission they hold, so they
  cannot hide a field from those who audit it.
- They never lower protection (§5) themselves; they may request it.
- They never change which objects are in an area, beyond a new object
  they create joining it. That join needs no approval only while the
  object has no records and is not a detail of an object outside the
  area.
- Administering an area grants no record access: reading records still
  needs the `read` flag and sharing, as `customise` does today.

### 5. Approval to lower protection

A change is **lowering** when it makes a value, record or object readable
or writable by a member who could not read or write it before, or lets a
member grant, approve or administer what they could not. A lowering change
is a request, applied only when a second administrator approves it.
Examples, not a complete list:

- removing or replacing a field's read or write permission;
- lowering a field's classification, turning encryption off, or composing
  a name (G17) from fields classified lower than the name;
- adding a flag to an object or area grant, granting `customise` or
  `administer`, or adding an object to an area that carries grants;
- granting a role any workspace permission (a duty, `records.view_all`,
  `records.modify_all`, `data.*.read` or `reveal`, a permission a field
  names), and adding a member to a role that holds permissions or grants;
- opening sharing defaults or sharing rules, or turning a master-detail
  relationship into a lookup;
- an elevation (§6).

A retired field's values never reattach to a new field of the same name,
so retiring and recreating a field is not a way round a field permission.

Changes that only raise protection (adding a field permission, raising a
classification, removing a flag or a permission, taking an object out of
an area) apply at once.

- A request names the change, the reason (10 to 500 characters, as for
  every change, §10) and the requester. Approvers hold the matching **workspace-wide** duty (members
  and roles: `members.manage`); delegated area administrators never
  approve. The requester never approves their own request, and an
  approver may not hold a role the change widens. A request lapses after
  7 days. With two or more holders there is no waiting period: the
  change applies as soon as another holder approves it.
- Approval re-runs every check, for the requester and the approver,
  against the current state. It is refused if the version of anything it
  depends on (the field, the grant, the area's membership, the role)
  changed since it was made. The approval screen shows the change in
  effective access, computed at approval.
- Requests, decisions and the applied change are recorded together in
  the security log (§10).
- The kernel's own paths (plugin installation, ADR 0035 G4's migrator)
  are not member changes. A plugin upgrade's review (ADR 0033 §2) lists
  every granted area the upgrade widens and every plugin field whose
  permission or classification it lowers, with the roles affected.
  Accepting the upgrade does not accept them: each is a request. Until it
  is approved, a new object stays out of the granted areas and a plugin
  field keeps its earlier permission and classification.
- A workspace with a single holder of a duty cannot get a second
  approval, and nor can a request no other holder may approve (every
  other holder holds a role it widens). The request then applies after 24
  hours unless cancelled, with every owner and security administrator
  notified when it is made. So that this cannot be arranged by removing
  the other holders, it is open only to a workspace that has had no other
  holder for the last 30 days: a member who held the duty at any time in
  that window counts as a holder, and elevated and break-glass holders
  never count. Until 30 days after the last other holder was removed, a
  request waits for an approver. In a workspace the 24-hour path is open
  to, and only there, the requester may instead **force** the change
  through at once: they re-authenticate (a fresh
  sign-in with the identity provider, not the session they already
  have), confirm the effective-access change shown to them, and give a
  reason. A forced change is marked as forced in the security log, and
  every owner and security administrator is notified. Forcing is never
  available where another holder could approve, nor within 30 days of
  the last other holder's removal.
- Automations, validation rules, lookup filters and formulas run with
  full access (G5), so one written by a member with the schema duty or
  `customise` could copy a protected value into an unprotected field. So
  a field an automation, formula or quick action fills from another
  field's value takes at least that field's read permission and
  classification, and anything that would weaken this is a lowering
  change.

### 6. Time-limited elevation

A member may request a duty, workspace-wide or on an area, for a limited
time (at most 8 hours) with a reason. An elevation is a lowering change
(§5): only workspace-wide holders of `objects.security.manage` approve
it, never the requester or someone it widens.

- It starts at approval and ends on its own. The engine checks expiry on
  every request and caches computed access for no longer than the
  elevation's remaining time; a revoked or expired elevation stops at
  once. Changes made while elevated stay, under their own audit; device
  replicas get the narrower definitions at their next sync, as for any
  change of access; scheduled reports and automations run as their
  owner's access at the time they run.
- **Break-glass.** A workspace owner may elevate themselves at once, for
  at most one hour, with a reason; every other owner and every security
  administrator is notified, and the elevation is marked in the security
  log (§10).
  Break-glass never approves requests and never skips §5. With no other
  owner to notify, a break-glass elevation also waits 24 hours, as a
  single-holder request does.
- Standing duties stay possible; elevation lets a workspace have none.

### 7. Role templates

A manifest may declare `[[role_templates]]`: a name, a description, the
plugin's own permissions and flags on the plugin's own areas (for
Contacts, "Contacts administrator": `customise` and `administer`
(`schema`) on `platform.contacts:all`).

- A template grants nothing. An administrator adopting it creates a
  workspace role from it, which goes through §5 like any widening grant.
- Upgrades never change an adopted role; the plugin page shows where a
  template and the roles made from it differ.

### 8. Not access

- **Namespaces** keep saying which plugin owns an object.
- **Solutions** (later): versioned, reviewed bundles of metadata changes
  moved between environments; deploying one never changes grants.
- **Tags** (later): free labels for finding and filtering objects in the
  Object Manager and reports; nothing reads them for access.
- **Navigation**: which objects a menu shows is chosen separately; an area
  may suggest a starting set.
- **Automated review** (later): an agent may read a pending change to
  protection, grants or delegation and attach its findings to the request,
  as a pull-request reviewer does. It is advice only: it never approves,
  never counts as the second administrator in §5, never shortens the
  24-hour delay, and its findings are recorded in the security log with
  the request.

### 10. Security log

Every change this ADR governs, and every attempt at one, is written to a
security log, so that who could see what, when, and on whose decision can
always be reconstructed.

- **Every change has a reason.** Each change this ADR governs, whether
  it lowers protection or raises it, applied at once or on approval, is
  refused without a reason of 10 to 500 characters from the member who
  makes it; an approval or rejection carries the approver's own reason.
- **What it records:** every event of every change and attempt, each as
  its own entry:
  - the changes themselves: areas and their objects; object and area
    grants; `administer` and `customise`; duties and other workspace
    permissions granted to roles; members added to or removed from
    roles; field read and write permissions; classification, purpose,
    retention and encryption; sharing settings; role template adoption;
    changes a plugin upgrade makes that widen access;
  - each step of a request: made, shown to approvers, approved,
    rejected, cancelled, lapsed, refused at approval because something it
    depended on changed, and applied;
  - each step of the single-administrator path: the request made, each
    notification sent and to whom, the 24-hour wait starting, the wait
    cancelled or ending, the change applied; and for a forced change, the
    re-authentication, the confirmation of the effective-access change
    and the change applied;
  - elevations: requested, approved, rejected, started, revoked, expired;
    break-glass, and each notification it sent;
  - every change refused by the no-escalation rules or by a missing
    reason.
- **Each entry** holds:
  - **who did it:** the member who made the change or request (and the
    member they acted for, if any), with their roles and duties at the
    time;
  - **who reviewed and authorised it,** when the workspace has more than
    one administrator: the approver (or the member who rejected it),
    their roles and duties at the time, their reason and when they
    decided; for a change applied by the 24-hour path or forced, that it
    had no second approver and why (the holder count at the time);
  - the reason, the change before and after (names, ids, permissions and
    flags, never record values), the effective-access change shown at
    approval, the source, the time and the request's correlation id;
  - for a step of a request, the request's id, so every entry about one
    change can be read together.
- It is written in the same transaction as the change, so a change is
  never applied without its entry, and a refused attempt is written in
  its own.
- It is append-only: no member, administrator or plugin can change or
  delete an entry. Entries are chained (each holds a hash of the one
  before), so a gap or an edit is detectable, and a verification route
  checks the chain.
- Holders of `objects.security.manage` and workspace owners read it;
  reading it is itself logged. It can be exported, and streamed to an
  external log store, in a documented format.
- It is kept at least as long as the workspace's audit retention and never
  less than a year; deleting a workspace's data deletes it last.
- Events and the general audit trail (`platform_audit`) still carry their own
  entries; the security log is the one place that holds the whole
  history of access decisions.

### 11. Contacts

At cutover (ADR 0035 slice 5), roles holding `contacts.settings.manage`
get `customise` on `platform.contacts:all`, and the v1 permission is no
longer checked. Until then, v1's definition routes on the engine follow
the engine's rules only: `customise` on the object with read access to its
records, or the schema duty.

### 12. Storage and API

- Tenant-scoped tables with `tenant_id`, tenant-first indexes and forced
  RLS: `object_areas`, `object_area_members`, `area_permissions` (flags and
  `administer` duties per role), `admin_requests`, `elevations` and
  `security_log` (append-only for the application role).
  SQLite replicas hold none of them.
- Routes under `/objects/areas` (list, create, update, delete, members,
  permissions per role), `/admin/requests` (list, approve, reject, cancel)
  and `/admin/elevations` (request, approve, revoke, break-glass).

## Alternatives considered

- **Permission sets.** Bundles of grants assigned to roles group grants,
  not objects: each set lists its own objects, so adding one object to
  "Sales" means editing every set that should cover it, and delegation
  has nothing to be scoped to.
- **Grants on namespaces.** All-or-nothing and impossible to curate; the
  workspace namespace `custom:` would be an implicit grant on every
  workspace object, widening by itself. The automatic plugin area gives
  the useful part.
- **Tags as access.** Whoever can tag can grant, and labels drift;
  who-sees-what becomes hard to audit.
- **Solutions as access.** Deploying would change who sees what.
- **Nested areas.** More reach per grant, but effective access becomes
  harder to explain and audit, and cycles must be refused.
- **Areas as navigation apps.** Changing a menu would change access.
- **One administrator permission.** Simplest, but the schema builder can
  lower protection alone and at once.

## Consequences

- Access can be granted once for a set of objects, and new objects added
  to that set (or to a plugin, on upgrade) are covered, visibly.
- A part of the workspace can have its own administrator without
  workspace-wide rights, and without plugin-specific permissions such as
  `contacts.settings.manage`.
- Lowering protection takes two people, or a delay in single-administrator
  workspaces; administrators are told why a change is waiting.
- Effective access is no longer read off one row: the Object Manager must
  explain where each flag comes from.
- Every `objects.manage` check is revisited once, to name its duty.

Delivery slices:

1. The security log, then duties: the three permissions, every check moved to its duty, the
   rollout grants, ADR 0038's classification under governance.
2. Areas: the model, automatic and declared plugin areas, workspace areas,
   area grants and the union in effective access, events, the Object
   Manager's areas and "where from" view.
3. Delegated administration: `administer` with duties, the no-escalation
   checks, new objects joining an area.
4. Approval to lower protection, including the plugin upgrade review
   and forcing a change in a single-administrator workspace.
5. Time-limited elevation and break-glass.
6. Role templates.

Solutions and tags are recorded in `docs/roadmap/README.md`.
