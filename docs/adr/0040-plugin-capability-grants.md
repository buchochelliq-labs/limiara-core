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
   manifest's `[capabilities]`. Installing a plugin for the first time
   grants what its version declares: enabling it is the approval. Enabling
   it again later, or a newer version becoming active, keeps the
   installation's grants as they are.
2. **Consumers wait for their events.** The worker's activation gate
   checks, for each delivery, that every event type the consumer handles is
   in the installation's granted `event_consume`. If one is missing, the
   delivery is deferred: it is retried without limit, with no effect and no
   inbox marker, exactly as for a worker linked against another build. Once
   the events are granted, the held events are handled, each once.
3. **Granting is an administrator's act.** `GET .../plugins/{plugin}/capabilities`
   answers what is granted, what the installed version declares, and what
   waits (`pending.event_consume`). `POST` with
   `{"event_consume": [...], "reason": "..."}` grants event types. Only
   event types the installed version declares can be granted
   (`422 plugin.capability_undeclared`), only to an installed plugin
   (`404 plugin.not_installed`), and only with a reason of 10 to 500
   characters (`422 validation.failed`). Both routes need
   `platform.plugins.manage`, reading included. Every grant is audited as
   `plugin.capabilities.granted` with the event types it added and the
   reason.
4. **Existing installations keep what they have.** The migration that adds
   the grants fills them from each installation's active version as the
   migration runs, before the release registers its manifests, so the
   widening a release brings is held like any other.
5. **First-party plugins follow the same rule.** Contacts' consumer of the
   object engine's field events waits in each workspace until it is
   granted there.

## Consequences

- A deployment cannot widen what a plugin receives in a workspace without
  that workspace's administrator. Until they approve, the broker keeps
  redelivering the held events with the consumer's retry delay.
- Held events are retried forever. A plugin whose widening is never
  approved keeps its events waiting. The capabilities route shows them as
  pending so the administrator can decide.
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
- A count of held deliveries per consumer in the worker's metrics.
