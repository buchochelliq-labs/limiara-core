# 0039: Object areas and administration

## Status

Proposed (2026-12-03). Builds on ADR 0015 (metadata-driven objects and
plugin namespaces), ADR 0016 (sharing), ADR 0033 §2 (plugin-declared
objects, install and upgrade), ADR 0035 G5 (field permissions) and G10
(customising one object), and ADR 0038 (personal data protection).

Decided by the product owner before design (2026-12-03):

- Access can be granted on a named set of objects, an **area**, as well
  as on one object. "Group" is kept for sets of members (public groups,
  #286).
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
  plugin areas `<namespace>:<name>`; `all` is reserved.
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
- Deleting an area removes its grants. Deleting an object removes it from
  its areas.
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
  schema duty's work on that object only, as today.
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
  themselves on that object, and never grants `administer`: only holders
  of the workspace-wide `objects.security.manage` delegate.
- They never change grants of a role they hold.
- They never lower protection (§5) themselves; they may request it.
- They never change which objects are in an area, beyond the objects they
  create joining it.
- Administering an area grants no record access: reading records still
  needs the `read` flag and sharing, as `customise` does today.

### 5. Approval to lower protection

These changes are requests, applied only when a second administrator
approves:

- removing or replacing a field's read or write permission;
- lowering a field's classification, or turning encryption off;
- adding a flag to an object or area grant, or granting `administer`;
- adding an object to an area that carries grants.

Changes that raise protection (adding a field permission, raising a
classification, removing a flag, taking an object out of an area) apply
at once.

- A request names the change, the reason (10 to 500 characters) and the
  requester. Any holder of the matching workspace-wide duty other than the
  requester may approve or reject it; it lapses after 7 days. Requests,
  decisions and the applied change are audited together, and the change
  is applied at approval against the definitions as they are then (a
  request whose target changed meanwhile is refused, not applied blind).
- The kernel's own paths (plugin installation, ADR 0035 G4's migrator)
  are not member changes and need no approval; a plugin upgrade's review
  (ADR 0033 §2) lists every granted area the upgrade widens and the roles
  it widens for, and the administrator accepting the upgrade accepts them.
- Open: a workspace with a single holder of a duty cannot get a second
  approval. Proposed: the request then applies after 24 hours unless
  cancelled, with every workspace owner notified when it is made.

### 6. Time-limited elevation

A member may request a duty, workspace-wide or on an area, for a limited
time (at most 8 hours) with a reason.

- Another holder of that duty approves it; it starts at approval and ends
  on its own. The engine checks expiry on every request; a revoked or
  expired elevation stops at once.
- **Break-glass.** A workspace owner may elevate themselves at once, for
  at most one hour, with a reason; every other owner and security
  administrator is notified, and the elevation is marked in audit.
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

### 9. Contacts

At cutover (ADR 0035 slice 5), roles holding `contacts.settings.manage`
get `customise` on `platform.contacts:all`, and the v1 permission is no
longer checked. Until then, v1's definition routes on the engine follow
the engine's rules only: `customise` on the object with read access to its
records, or the schema duty.

### 10. Storage and API

- Tenant-scoped tables with `tenant_id`, tenant-first indexes and forced
  RLS: `object_areas`, `object_area_members`, `area_permissions` (flags and
  `administer` duties per role), `admin_requests` and `elevations`.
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

1. Duties: the three permissions, every check moved to its duty, the
   rollout grants, ADR 0038's classification under governance.
2. Areas: the model, automatic and declared plugin areas, workspace areas,
   area grants and the union in effective access, events, the Object
   Manager's areas and "where from" view.
3. Delegated administration: `administer` with duties, the no-escalation
   checks, new objects joining an area.
4. Approval to lower protection, including the plugin upgrade review.
5. Time-limited elevation and break-glass.
6. Role templates.

Solutions and tags are recorded in `docs/roadmap/README.md`.
