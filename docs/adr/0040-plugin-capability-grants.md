# 0040: Plugin capability grants

## Status

Accepted (2026-12-03). Builds on ADR 0005 (the plugin registry and
lifecycle), ADR 0008 (inbox consumption), ADR 0009 (plugin worker
contributions) and ADR 0010 (the plugin execution context).

Decided by the product owner (2026-12-03):

- The rule is the same for every plugin, first-party plugins included.
- One permission approves a grant: `platform.plugins.manage`, with a
  reason, audited. It becomes a two-administrator request once object
  administration (ADR 0039) is in place.
- Events a consumer is not yet allowed to receive are held, not dropped.

## Context

A plugin's manifest declares the runtime capabilities it needs, among them
the event types it consumes (`capabilities.event_consume`). The registry
checks a manifest when it is registered, and the worker refuses to start
when the linked code and the declarations differ (ADR 0009). Nothing
records what each workspace agreed to. A release whose manifest declares
a new consumed event starts receiving that event in every workspace with
the plugin enabled as soon as it is deployed. The administrators of those
workspaces are never asked. The registry's manifest for a version is
also replaced at startup, so the manifest a workspace enabled is not kept.

Contacts is about to consume the object engine's field events (ADR 0035,
slice 4) and is the first plugin to widen what it consumes after it was
installed. A security review of that change asked for an approval step.

## Decision

1. **Grants are kept per installation.** Each workspace's installation of
   a plugin keeps `granted_capabilities`, a JSON object shaped like the
   manifest's `[capabilities]`. Enabling a plugin for the first time in a
   workspace grants what its version declares: enabling it is the
   approval. Enabling it again later, or a newer version becoming active,
   keeps the installation's grants as they are. That includes enabling it
   again after removal.
2. **Events wait for their grant.** For each delivery, the worker's
   activation gate checks that the event's type is in the installation's
   granted `event_consume`. Each event type is decided on its own, so a
   consumer keeps receiving the events it was granted while a newly
   declared one waits. An event that is not granted is **held**: it is
   kept in the workspace's held deliveries (`inbox_held`), and the broker
   delivery is acknowledged. It has no effect and no inbox marker.
   One durable broker consumer serves every workspace. Leaving such events
   pending in the broker would, in time, stop that consumer for the
   workspaces that did grant them, so they are held in PostgreSQL instead.
3. **Held events are released once.** On each reconciliation tick the
   worker reads, through one bounded cross-tenant routine, the held events
   whose workspace has since granted them or no longer runs the plugin.
   It consumes each again through the gate, in the workspace's own
   transaction. The held row is removed in the transaction that applies or
   skips the event, so each event is released exactly once. A release that
   does not complete, for example on a worker linked against another
   build, waits before it is tried again, doubling from a minute up to an
   hour. One workspace's failing events therefore cannot fill every pass.
   The routine starts from the plugin's installations and looks up only the
   granted event types, so events a workspace never grants are not scanned.
   Held rows name their plugin, and a plugin's transaction reaches only its
   own, compared exactly. An event the
   consumer refuses for good is dropped, as the broker terminates such a
   delivery. An event whose workspace stops running the plugin is released
   without effect, as a delivery to a disabled installation is.
4. **Granting is an administrator's act.** `GET .../plugins/{plugin}/capabilities`
   answers what is granted, what the installed version declares, and what
   waits (`pending.event_consume`). `POST` with
   `{"event_consume": [...], "reason": "..."}` grants event types. Only
   event types the installed version declares can be granted
   (`422 plugin.capability_undeclared`), only to an installed plugin
   (`404 plugin.not_installed`), and only with a reason of 10 to 500
   characters on one line (`422 validation.failed`). Both routes need
   `platform.plugins.manage`, reading included. Every route on one plugin
   is matched by its path segments, so a plugin id cannot make it look like
   another route. Every grant that adds an event type is audited as
   `plugin.capabilities.granted`, with the event types it added and the
   reason. Every refused grant is audited as `plugin.capabilities.refused`,
   with its stable code.
5. **Existing installations keep what they have.** The migration that adds
   the grants fills them from each installation's active version. The API
   registers a release's manifests only once the core migrations have run,
   because registering replaces a version's stored manifest. The backfill
   therefore reads the manifests of the previous release, and the widening
   a release brings is held like any other.
6. **First-party plugins follow the same rule.** Contacts' consumer of the
   object engine's field events waits in each workspace until it is
   granted there.

## Consequences

- A deployment cannot widen what a plugin receives in a workspace without
  that workspace's administrator. Held events cost a row each in
  PostgreSQL, not broker capacity, so other workspaces are not slowed.
- Held events wait indefinitely. A plugin whose widening is never
  approved keeps its events waiting. The capabilities route shows the
  pending event types so the administrator can decide, and the worker
  counts held and released deliveries
  (`limiara_plugin_deliveries_held_total`,
  `limiara_plugin_held_deliveries_released_total`).
- Released events can arrive after newer ones: once a grant lands, new
  deliveries apply at once, while older held events are released on the
  next tick. Consumers already handle events out of order, since the
  broker redelivers.
- Grants bind what the platform delivers to a plugin. They are not a
  sandbox for native plugin code, which ADR 0010 already trusts with its
  own transaction. Wasm and service plugins never get database access, so
  they cannot change their grants.
- Grants only ever grow in this decision. Withdrawing a grant, which
  would have to decide what happens to the events already held, is a
  follow-up.

## Follow-up

- The other runtime capabilities (`event_publish`, `outbound_http`,
  `secrets`, `object_storage`, `database`, `audit`) are recorded with the
  same grants but not yet enforced against them. Each joins as the
  runtime that uses it checks the grant.
- A page in the web app's plugin administration that lists pending
  capabilities and asks for the reason, so administrators need not call
  the API.
- Two administrators for a grant, once ADR 0039's requests exist.
- Withdrawing a grant.
- A gauge of the deliveries currently held per consumer, and a retention
  limit for held events a workspace never grants.
