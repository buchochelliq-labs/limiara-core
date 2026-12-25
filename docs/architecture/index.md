# How the parts fit together

Limiara is one platform that runs in two places: on a server, and on a phone or
computer. Both use the same **object engine**, so a rule or a permission means
the same in each.

![The web app and the device app talk to an API server, which holds the object engine and plugins and keeps records in PostgreSQL. A worker does background work and passes events to NATS JetStream. The device app has its own object engine and encrypted database.](/limiara-architecture.svg)

The same in words:

| Part | What it does | Where it is |
| --- | --- | --- |
| Web app | Every screen. Runs in a browser and inside the device app | `apps/web` |
| API server | Signs people in, checks access, serves records | `apps/api` |
| Worker | Publishes events, runs background automations, bulk jobs, plugin work and notifications, and removes old deleted records | `apps/worker` |
| Object engine | Objects, fields, records, access, rules, queries, history | `crates/platform-objects` |
| Plugins | Contacts, Sales, Field Service, Activities, Themes | `plugins/` |
| Device app | The web app, the engine and an encrypted database in one app | `apps/device-shell`, `crates/platform-device` |
| PostgreSQL | The server's records. Every workspace is kept apart by the database itself | |
| NATS JetStream | Carries events to plugins and other systems | |

The API server is one program, not many small ones. That is
[on purpose](../adr/0001-modular-monolith-first.md).

## The object engine

Records are not hard-coded tables. An object such as Job is a **definition**:
its fields, rules, actions and who may use it. The engine stores the definition
and serves lists, forms, search and history from it. Objects you make and
objects a plugin brings work alike.

Every save goes through the same steps, in one database transaction: check
access, run the automations that act before saving, check the rules, write the
record with its history and change log, run the automations that act after
saving, and write the events.

[Metadata-driven objects](../adr/0015-metadata-driven-objects.md) has the
decision; [Objects API](../api/objects.md) has the detail.

Contacts came before the engine and has tables of its own. A server keeps using
them until its operator
[moves a workspace over](../operations/migrations.md#moving-contacts-to-the-object-engine);
local workspaces use the engine from the start.

## Plugins

The core knows nothing about customers or jobs. Plugins bring those, in one of
these ways:

| Kind | What it is | State |
| --- | --- | --- |
| Declared | A `plugin.toml` with objects, pages, cards, actions and themes; no code | Works. Sales, Activities, Field Service and Themes are made this way |
| Native | Rust code built into the server, trusted | Works. Contacts uses it |
| Device | Swift, Kotlin or Rust inside the app | Works. The app's own push and maps use it |
| WebAssembly | Code in a sandbox | Not ready: only the refusals are tested |
| External service | A separate program, in any language | Not ready: only the protocol is written |

A plugin works through the platform's own interfaces. Permissions, audit and
the workspace boundary apply to it as to everyone.
See [Native plugins](../plugins/native-plugin.md),
[Declaring objects](../plugins/objects.md) and
[Device plugins](../plugins/device-plugins.md).

## On a device

The app keeps each workspace in its own encrypted database. Its key is in the
device's keychain; on Linux that keeps it only until the member logs out. The web app inside talks to a small bridge in the same
process. The bridge answers the server's own routes, so the screens are the
same, and nothing listens on the network. The one exception: while someone signs in
on a computer, the app waits for the browser's answer on `127.0.0.1:47185`,
which only that computer can reach.

A workspace on a device is one of two kinds:

- a **local workspace** lives only there. The member owns it, and there is no
  server;
- a **synced workspace** is a copy of what the member may see on a server.

[Limiara on the phone](../adr/0024-limiara-on-device.md) has the decision, and
the [Device API](../api/device.md) lists what each kind can do.

## Sync

1. The device asks the server for changes since it last asked, and gets only
   what the member may read.
2. Changes made on the device wait in a queue and go up in order, each with the
   version it started from.
3. If someone changed the same record meanwhile, changes to different fields
   are merged. For the same field, the member chooses.
4. If the member loses access to a record, the device erases it.

On iPhone, a silent notification can say that there is something new. It
carries the workspace's id and nothing else.

## Events

A change and its event are saved together, so neither can exist without the
other. The worker then publishes the event, at least once: whoever receives it
must cope with a repeat. See [Events](../api/events.md).

## Read on

- [Security](../security/index.md): what protects the data
- [Open-core boundary](open-core.md)
- [How screens are built from metadata](metadata-driven-ui.md)
- [Customisation](customisation-model.md),
  [public ids](id-design.md) and [persistence](persistence-and-indexing.md)
- [Decisions](../adr/0001-modular-monolith-first.md): why, one page each
