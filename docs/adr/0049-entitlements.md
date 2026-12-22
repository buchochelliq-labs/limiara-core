# 0049: Entitlements: the features a workspace may use

## Status

Proposed (2026-12-22). A design decision only: nothing in it is built yet.
Fills in ADR 0006 (entitlements and the open-core boundary), which named
the boundary but not its rules. Builds on ADR 0012 (plugin extensions and
the separation of permissions, capabilities and entitlements), ADR 0024
§7 (the edition boundary on the device), ADR 0034 (the assistant bridge)
and ADR 0046 (guided create).

Agreed in discussion (2026-12-22):

- Features are switched on per workspace, by **feature keys**. The core
  never names who turns a key on or why: the deployment's entitlement
  provider decides which keys a workspace has, outside this repository.
- **A lapsed feature becomes read-only.** Its data stays visible and is
  never deleted; only new writes through it stop.
- **Everything one business needs to run itself stays in the core**,
  quotes included. A local workspace on one device has every core feature
  and no entitlement checks at all.
- **Voice works in every workspace**, with more behind keys: the core carries
  the neutral parts (answering a guided create's steps by voice), and
  anything beyond them is a feature key.
- Entitlements are **never authorization**: on, every action is still
  checked as the member; off, nothing a member may see is decided by it.

## Context

ADR 0006 drew the open-core boundary and ADR 0012 kept three things apart:
what a member may do (permissions), what a plugin's code may reach
(runtime capabilities), and what a workspace has (entitlements). The code
has the start of the third: `platform-entitlements` defines
`EntitlementService` (`has_feature`, `numeric_limit`) with a community
implementation, the database has an `entitlement_snapshots` table per
tenant under row-level security, and a plugin manifest can list
`[entitlements] required`.

What is missing:

- **States.** A feature is on or off; there is no way to say "this was on
  and has lapsed", so a lapse could only hide data or leave it writable.
- **The device.** Nothing reaches the replica, so the phone cannot tell
  whether a feature is on, and the assistant bridge has no neutral way to
  answer "this feature is off here".
- **Where it is checked.** Nothing says which paths consult it, so each
  feature would invent its own check.
- **Who sets it.** Nothing says how a snapshot is written, by whom, or
  how that is audited.

Add-ons outside this repository build on the core's public interfaces
only. They need the same answer as the core's own features, read the same
way, and must not reach the server or the database to get it.

## Decision

### 1. Terms

- **Feature key**: a dotted, lower-case name for one capability a
  workspace may have, such as `members.multiple` or `assistant.sentences`.
  A key names what the feature does, never who provides it or on what terms.
- **Limit key**: a dotted name for a number a workspace may use up to,
  such as `members.max`.
- **Entitlement snapshot**: a workspace's keys and limits at a moment,
  with a version.
- **Entitlement provider**: whatever writes snapshots. The core ships
  one that turns on every core key; a deployment can plug in its own.

### 2. States

Each feature key is in one of three states:

| State | Reads | Writes through the feature | Shown in the app |
| --- | --- | --- | --- |
| `on` | yes | yes, checked as the member | as usual |
| `read_only` | yes | refused with `entitlement.read_only` | as usual, with the write actions replaced by a neutral note |
| `off` | no new reads through the feature | refused with `entitlement.off` | hidden |

A key the snapshot does not mention is `off`, except core keys, which are
`on` unless the snapshot says otherwise.

`read_only` is what a provider sets when a workspace stops having a feature it had. It never deletes,
hides or exports anything on its own: records made through the feature
stay readable through the ordinary object paths, with the member's
permissions, sharing and field security as always, and stay in exports.
Going back to `on` restores writing with nothing to migrate.

A limit is a number. Reaching it refuses the action that would pass it
(adding a member beyond `members.max`) with `entitlement.limit`; nothing
already over a lowered limit is removed, but no more is added until it is
back under.

### 3. Never authorization

An entitlement only ever **narrows**. When a key is `on`, every action
through it is still checked as the member: permissions, sharing, field
security, validation, the assistant policy and confirmation. When a key
is `off` or `read_only`, the refusal is the entitlement's own code, never
a permission error, so a member is never told they lack a permission they
have. No code path may treat an entitlement as a grant.

### 4. Where it is checked

- **On the server.** Every route, job or action that belongs to a feature
  key asks `EntitlementService` before it runs, in the same transaction
  as the work, after authentication and tenant context and before the
  permission check. Plugins declare the keys their routes, objects or
  actions need in their manifest (`[entitlements] required`, extended to
  name a key per object or action), and the kernel checks them; plugin
  code cannot skip the check or read another workspace's snapshot.
- **On the device.** The server puts the workspace's snapshot into the
  replica's definitions, read-only, beside the assistant policy. The
  device checks the same keys before a write lands in the replica, and
  the server checks them again when the write is pushed, against the
  snapshot it has then, as it does for the assistant policy (ADR 0034
  §4). A write the device allowed and the server refuses is handled as
  any other rejected push (ADR 0024 §3).
- **In the assistant bridge.** The bridge's `describe` reports whether
  each feature it uses is on, read-only or off, and its operations answer
  with the neutral codes above. An add-on learns whether it may run from
  the bridge, never from a key file, a hard-coded list or a call to
  the server of its own.
- **In the web app.** The shell hides what is `off`, replaces write
  actions on what is `read_only` with a short note, and still handles the
  server's refusal in case the two disagree.

### 5. Local workspaces

A local workspace on one device (ADR 0024) has no server and no
provider. Every core key is `on` there and nothing else is: features
that need a server, such as more than one member or sync, simply do not
exist in it. A local workspace never checks anything outside the device and
never fails because it cannot reach anyone.

When a local workspace is moved to a server (§8), it takes whatever the
server's snapshot says from then on.

### 6. Who sets a snapshot, and audit

- The provider writes a workspace's snapshot through one kernel service,
  never by writing the table directly. Each write records the provider,
  the previous and new state of every key that changed, and a reason,
  in the audit log.
- On a self-hosted server the operator's provider is the authority. The
  core's own provider turns on every core key; nothing in the core
  calls out to anyone to decide.
- Workspace administrators see their workspace's keys and states, read
  only, in Settings. Changing them is the provider's job.
- A snapshot change reaches devices on the next sync. Until then a
  device may allow a write the server then refuses (§4).

### 7. Errors

| Code | When | Member-facing sentence (shell catalogue) |
| --- | --- | --- |
| `entitlement.off` | The feature is not available in this workspace. | "This isn't available in this workspace." |
| `entitlement.read_only` | The feature has lapsed; its data can be read. | "This can be viewed but not changed in this workspace." |
| `entitlement.limit` | The action would go past a limit. | "This workspace has reached its limit for this." |

The sentences say only what the member can and cannot do here. Anything
more is for the deployment to say, outside the core.

### 8. What this ADR does not decide

- **Moving a local workspace to a server**, keeping its records, its
  history and its outbox. It needs its own ADR, because it touches sync,
  identity and conflicts, not only entitlements.
- **A messaging provider extension point** (texts and messages to
  customers through a provider an add-on supplies). Its own ADR.
- **Voice.** The core's part (answering a guided create's steps by voice)
  and the bridge running a whole guided create are their own ADRs; this
  one only says that anything beyond the core's part is behind a key.
- Which keys a deployment's provider turns on for which workspaces.

### 9. Slices

1. **States and the service.** `EntitlementService` answers a state per
   key and a limit per limit key; the snapshot gains a version; the
   provider service writes it and audits each change; the error codes and
   sentences. Conformance tests: `read_only` reads and refuses writes,
   `off` refuses both, a limit refuses only what passes it, and no
   entitlement grants anything a permission refuses.
2. **Manifest keys.** `[entitlements] required` per object and per
   action; the kernel checks them on every route and job.
3. **The replica and the bridge.** The snapshot in the replica's
   definitions; the device's check before a local write and the server's
   re-check on push; `describe` and the bridge's codes.
4. **The web app.** Hidden when `off`, a note instead of write actions
   when `read_only`, and the administrators' read-only view in Settings.

## Alternatives considered

- **Named bundles in the core** (`if bundle == "team"`): rejected. It ties the
  open core to one deployment's choices, and every new bundle would be a code change.
- **Hide lapsed data**: rejected. Members would lose sight of their own
  customers and jobs because a feature was switched off; read-only keeps their
  work and stops only new use.
- **Delete after a grace period**: rejected for the same reason, and
  because deleting is not reversible.
- **Key files checked on the device**: rejected. A file on the
  device can be copied or edited, and checking it would put a
  deployment's rule inside the core. The server decides and the replica carries the
  result.
- **Entitlements as permissions** (a role that holds `members.multiple`):
  rejected by ADR 0012. A permission says what a member may do; an
  entitlement says what the workspace has. Mixing them would let a
  workspace's feature state decide what a member may see.

## Consequences

- Features keep one way to be switched on, the same for the core and for
  add-ons, and read-only is a state every feature handles from the start.
- Every write path that belongs to a feature consults one more check,
  with its own code and sentence.
- The replica carries a little more definition data, and a snapshot
  change takes effect on the device at the next sync.
- Which workspaces get which keys stays entirely outside this repository.

## Open questions

- The first feature and limit keys, and their names. Proposed:
  `members.multiple`, `members.max`, `assistant.sentences`.
- Whether `read_only` should also stop sending scheduled messages and
  running automations that belong to the feature, or only member writes.
  Proposed: it stops all new writes through the feature, automations
  included.
- How long a device may keep using a snapshot it has not refreshed
  before it treats keys other than core keys as `read_only`. Proposed: never; the server's
  re-check on push is the guard.
