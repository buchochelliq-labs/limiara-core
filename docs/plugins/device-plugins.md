# Device plugins

Native plugins in the Limiara app (`apps/device-shell`) are Tauri plugins
with a Rust half and, on phones, a Swift half for iOS and a Kotlin half
for Android, as `device-push` is ([ADR 0030](../adr/0030-push-notifications.md) §5).
They get nothing ambient: each one declares the local-only capabilities it
uses, and the shell hands it a handle for exactly those
([ADR 0024](../adr/0024-limiara-on-device.md) §6). These capabilities are
not user permissions and grant nothing in the workspace. A plugin that
needs record content reads it through the engine as the signed-in member,
so sharing, permissions and the offline lease still decide.

## Local capabilities

| Capability | What it reaches |
| --- | --- |
| `device.replica_changes` | The replica change feed: what changed in the device's copy of the workspace, by id. |
| `device.route_context` | The current-route context: which object or record the web shell shows, by id. |
| `device.assistant` | The assistant bridge: the `assistant.v1` operations and the index stream, for a system assistant. |
| `device.activity` | What the phone shows as in progress on its lock screen ([ADR 0054](../adr/0054-notifications-the-phone-writes.md) §2): a label, a start time, about when the member arrives if known, the time from which that is no longer known to be true and an opaque token, or nothing; and reporting that it was tapped. It reads no record, but what it shows comes from the member's records and a tap is taken as the member's, so it is the shell's own: no plugin an app adds may declare it. |
| `device.notices` | The notices the phone shows at a time of their own ([ADR 0054](../adr/0054-notifications-the-phone-writes.md) §2): a text, a time and an opaque id each; and reporting that one was tapped. It reads no record, but which there are comes from the member's records, so it is the shell's own: no plugin an app adds may declare it. |
| `device.arrival` | The arrival prompt's circles (ADR 0041 §13): an opaque token, a centre, a radius and a window each, with the question's words; and reporting that one was entered, left or answered. It reads no record, but the centres come from the member's records, so it is the shell's own: no plugin an app adds may declare it. |
| `device.map` | The phone's own map under a page of the app ([ADR 0041](../adr/0041-field-service.md) §10): numbered pins with a label, a look and a place each, and the rectangle they are drawn in, or nothing; and reporting that a pin was tapped or the picture is missing. It reads no record, but the pins come from the member's records, so it is the shell's own: no plugin an app adds may declare it. |

Declare them with `platform_device::capabilities::PluginDeclaration`, and
ask the controller for the grant when the shell builds the plugin:

```rust
let declaration = PluginDeclaration::new("device-route-probe", &["device.route_context"])?;
let grant = controller.grant(&declaration);
let routes = grant.route_context()?;      // declared: a subscription
let refused = grant.replica_changes();    // not declared: device.capability_not_granted
```

An unknown capability name refuses the whole declaration
(`device.capability_unknown`). Two need an OS
permission, asked when the member turns the feature on: `device.arrival`
(location and notifications) and `device.notices` (notifications).
`device.map` needs none to draw; showing the member on the map asks for
location while the app is in use, at their first tap. The
web view reaches none of them: no route of the local command bridge
serves the feed, and the route context only takes messages from the web
shell, never hands them back.

A local workspace grants only `device.arrival`, `device.activity`,
`device.notices` and `device.map`
([ADR 0054](../adr/0054-notifications-the-phone-writes.md) §2); the feed,
the route context and the assistant stay closed there.

## The activity in progress

`grant.activity()` gives an `ActivityHandle`. `changed()` answers what
the OS should show once the app knows it, then each time it changes and
each time the app comes in front: `Some` of a label, a start time, the
time from which that is no longer known to be true (both in seconds
since the Unix epoch; the second is the end of the workspace's lease,
and none in a workspace on the phone only) and a token, or `None` for
nothing. Make
the OS show exactly that. Until the first answer, touch nothing the OS
holds: a launch that cannot yet tell what is open ends nothing, and
quitting the app says nothing either. Call `handed()` with each answer
once the OS replied, whatever it replied: before the shell opens another
app over itself, it waits for that, for a second at most. `tapped()` reports that the member
tapped it; the shell then tells the page which object's list to open.

Which record is in progress is decided in `platform-device`, reading as
the member: their own records (`owner = $me`) that a plugin's
[`[[progress_activities]]`](objects.md#activities-in-progress) declares,
the earliest started first, and only for the declarations the member
turned on, on this device. Where a declaration names an earlier state, a
record in it comes after every record in progress, the last to enter it
first. The token is new when
a record moves from one state to the other. Nothing is shown after the record is done,
deleted, reassigned or unreadable, after sign-out, a wipe, a locked
lease, the plugin being disabled or another workspace being opened.

The shell's own `device-notices` plugin (iOS) is the only holder, and
that is enforced as for `device.arrival`
(`device.capability_shell_only`). Its Swift half maps `show` onto one
Live Activity (ActivityKit) requested without a push type, so only the
app on the phone can change it. It uses no App Group, no shared
container and no stored value, and logs which step ran, never a label or
a time. The activity is drawn by the app's widget extension
(`apps/device-shell/src-tauri/activity-extension`, bundle identifier
`app.limiara.shell.activity`), which `scripts/ios-activity-extension.sh`
adds to the generated Xcode project; the two share one Swift file for
the activity's type.

- **iOS versions.** Live Activities need iOS 16.1: every ActivityKit call
  is behind `#available(iOS 16.1, *)`, and `ActivityContent` with the
  calls that take it (iOS 16.2) behind `#available(iOS 16.2, *)`, with
  the iOS 16.1 forms otherwise. The extension's minimum is iOS 16.1; the
  app's own minimum is unchanged, and an older iOS, an iPad and Android
  answer `unavailable`. The Dynamic Island exists on iPhone 14 Pro and
  later; other iPhones show the lock screen only.
- **Stale.** From iOS 16.2 the activity carries the time the app gives
  as its stale date. With an arrival it is that moment, and whenever the
  extension is drawn after it, it shows the label and the time since without
  it. That iOS draws it again at that moment with the app closed is still to
  be seen on an iPhone.
  Without one it is the end of the workspace's lease, and the extension
  then shows only the app's name. iOS 16.1 has none, and is given no
  arrival.
- **Taken off by the member.** The plugin remembers, in memory only,
  which token it last asked iOS to show and when; if iOS no longer shows
  it before its own eight hours, the member removed it, and it is not
  started again for that token.
- **Not yet run.** The Swift is compiled first by CI's iOS simulator job,
  which also checks the extension is inside the app. It has not run on
  an iPhone: the lock screen and the Dynamic Island, a start from the
  Start tap, the end on Done, the eight-hour end and the restart on
  coming forward, the tap, and what a force-quit does are unchecked.

## Notices

`grant.notices()` gives a `ReminderHandle`. `changed()` answers every
notice the OS should hold, once the app knows it, then each time that
changes and each time the app comes in front: the pending ones, each with
an id, a text and a time (seconds since the Unix epoch), and the ids of
those already shown whose record is still ahead. Make the OS hold exactly
those: write the pending ones, leave the shown ones, and clear everything
else this plugin wrote, pending or shown. Then call `holds(change)`: an
app woken in the background waits for it before it tells the OS that it
is done. When the OS could not be made to hold them, say nothing and try
again: an empty list is what clears them after a sign-out or a wipe.
Until the first answer, touch nothing. `tapped(id)` reports a tap.

What there is to hold is decided in `platform-device`, reading as the
member: their own records that a plugin's
[`[[reminders]]`](objects.md#reminders) declares, in the next seven days,
the member's lead time before each; at most eight pending, one for
records at the same time, none after the lease and none whose time has
passed.

The shell's own `device-notices` plugin (iOS) is the only holder
(`device.capability_shell_only`). Its Swift half writes local
notifications:

- **Identifiers** start with `device.notices.`; the arrival prompt's start
  with `device.arrival.`. Each plugin reads, changes and removes only its
  own, and hands on what the notification centre's one delegate hears
  about the other's.
- **Content** is the text and the default sound: no title, subtitle,
  badge, category, thread or attachment.
- **Time.** The trigger is a date and time spelt out in UTC, so summer
  time and another time zone move nothing. A clock the member sets by
  hand moves it with the clock.
- **iOS versions.** Time-sensitive is behind `#available(iOS 15.0, *)`,
  the banner and list options behind iOS 14. An iPad answers
  `unavailable`.
- **Not yet run.** CI compiles the Swift. Everything else needs an
  iPhone: a notice shown with the app closed, force-quit and in a Focus;
  the tap, from a cold launch too; a clear after a sign-out, a wipe in the
  background, and a turn-off; how soon iOS says a removed notice is gone
  (until it does, the clear counts as refused and is tried again after ten
  seconds); and both plugins' notifications side by side.

## Arrival circles

`grant.arrival()` gives an `ArrivalHandle`. `changed()` answers the watch
list once it is known and each time it changes: make the OS hold exactly
those circles, and remove everything on an empty list. `entered(token)`,
`left(token)` and `accepted(token)` report what happened; the shell then
reads, as the member, what the token stands for. The shell's own
`device-arrival` plugin (iOS) is the only holder, and that is enforced:
an [added plugin](#plugins-an-app-adds) that declares `device.arrival` is
refused with `device.capability_shell_only`, because a circle's centre
is derived from a record and an answer reported here is taken as the
member's. Its Swift half uses Core Location region
monitoring and a local notification (iOS 13), reads the authorization
status with the iOS 14 API where it exists, and sets time-sensitive
delivery on iOS 15 and later. It is built by CI's iOS job but has not
yet run on an iPhone.

A place asked about is not asked about again until the phone has left it
and come back after its circle's start. The holder owns that memory and
keeps it across a restart of the app, where it can read it when the OS
reports an entry or a leave behind a locked phone; the shell has nothing
of its own it can read then. The rule is
`platform_device::arrival::AskedPlaces`, with a table of cases
(`crates/platform-device/tests/asked_places.json`); the holder does not
call it, and has the same rule in its own language. What is written for
each place asked about and still watched is its token, whether the phone
has left since, and the end of its window: no position and no time of
arriving. Each watch list makes it hold only the places on the list, so
an empty list forgets everything, and a launch forgets only the places
whose window is over. A holder that cannot make its memory follow a list
answers the list with an error, and the shell hands it again.

On iOS it is a file in a folder of the app's own that is left out of
backups. The times of the file that an app can set are set to a fixed
date after each change; the time of the last change to the file's own
entry cannot be, and says when the phone last entered or left a watched
place (ADR 0041 §13, an accepted residual). The plugin also asks iOS
which side of a circle the phone is on, for a place it is not known to
have left. The calls it uses need no more than iOS 13.

## The map

`grant.map()` gives a `MapHandle`. `changed()` answers what to draw each
time it changes: the map's number, the revision of its pins, its pins, the rectangle in the page's
points, whether something of the page covers it, and which pin is chosen;
or nothing. Draw exactly that, above the web view and only inside the
rectangle, and on nothing remove every pin and the member's position. A
map with a new number starts by showing all its pins; the same number
keeps what the member moved it to. `tapped(map, revision, number)`,
`picture(map, missing)` and `position_ended(map, why)` report what happened;
a report about a map that is no longer shown, or a tap on pins that have
changed since, is dropped. `active(active)` says whether the app is in
front.

The shell's own `device-maps` plugin (iPhone, MapKit) is the only holder,
and that is enforced as for `device.arrival`. It may show the member's own
position, at their tap, and answers only whether it does: a position is
never returned, stored or logged. For the way to a pin, which the member asks
for, MapKit sends it to Apple, and the plugin answers how long and how far. It is built by CI's iOS job but
has not yet run on an iPhone. The page's side is
[`/api/device/map`](../api/device.md#the-map-on-a-device).

## The replica change feed

A `ChangeSubscription` yields `FeedEvent`s: a sequence number, the
workspace, and one change. Changes carry ids, never field values
([ADR 0034](../adr/0034-assistant-bridge.md) §9):

| Change | Meaning |
| --- | --- |
| `upserted (object, record)` | Created, changed or undeleted, on the device or on the server. |
| `removed (object, record, reason)` | `deleted`, on either side and including a delete that won a conflict, or `access_lost`, when sharing or permissions changed on the server. |
| `object_removed (object, reason)` | Every record of the object at once: `left_replica` (deleted, or no longer readable) or `plugin_suspended` for an object a plugin declared. |
| `definitions_changed (metadata_version)` | Fields, labels or other definitions moved; re-read what you derive from them. |
| `workspace_locked`, `workspace_unlocked` | The offline lease locked the replica, or a sync reopened it. |
| `workspace_cleared (reason)` | `signed_out` or `wiped`: the last event for the workspace, published before its files are deleted. |
| `rebuild (reason)` | `subscribed`, `opened` (a workspace opened) or `fell_behind`: rebuild from the records you can list. |

Delivery is at least once, in the order changes were committed, while the
app runs. The feed keeps the latest 1,024 events; a subscriber that falls
further behind gets `rebuild` and carries on from there. It is not
persisted, so a plugin rebuilds at launch. Treat events as prompts to read
again, not as counts: an `upserted` record you can no longer read is gone.

## The current-route context

A `RouteSubscription` holds the latest `CurrentRoute`: the workspace, a
route pattern (`home`, `object`, `new_record`, `record`, `search`,
`settings` or `other`), and the object and record id where the pattern has
them, or nothing when no workspace page is shown. It holds one value, so a
slow plugin sees where the shell is now rather than every step. The route
never steps back: the web shell sends one message at a time, and the bridge
keeps the latest one it received over an earlier one it is still checking.
When the shell shows no workspace page while the workspace stays open, such
as when every feature is disabled, the route is `other`.

The web shell sends it only to a host whose UI contributions carry
`route_context: true`, which the server's never do. It sends the pattern's
name, never the address, so search terms and filters stay in the page. The
bridge treats the message as untrusted data: it accepts only that shape,
an object the member reads in the replica and a record id of that object,
and passes it on as data.

## The assistant bridge

A plugin that connects a system assistant (Siri's App Intents on iOS,
AppFunctions on Android) declares `device.assistant` and gets an
`AssistantBridge` from `grant.assistant()`
([ADR 0034](../adr/0034-assistant-bridge.md)). No route of the local
command bridge and no Tauri command serves it, so nothing in the web view
can reach it. The bridge holds all of the logic; the plugin's Swift or
Kotlin half maps the platform's calls onto bridge requests and the answers
back onto the platform's types, and never reads the replica, checks
permissions, formats values or writes its own messages.

### Requests and answers

Every request is an `AssistantRequest` under the `assistant.v1` contract,
as Rust types or as JSON through `call_json`. The contract file,
`crates/platform-device/contract/assistant.v1.schema.json`
(`platform_device::assistant::SCHEMA`), is a JSON Schema of every request,
answer and index update, with each code's sentence; code the native half
against it:

```json
{"contract": "assistant.v1", "assistant": "siri", "device_unlocked": true,
 "operation": {"name": "get", "object": "custom:account", "record": "a01-0000000001"}}
```

- `assistant` is `siri` or `gemini`. The shell builds the bridge for its
  platform's assistant, and a request naming another is refused.
- `device_unlocked` is what the platform says. Require an unlocked device
  with the platform's own setting as well; the bridge refuses a locked one
  (`assistant.device_locked`), so a mistake fails closed.

Every call runs as the signed-in member through the command bridge, so
permissions, sharing, field-level security, validation rules and lookup
filters apply as they do in the app. Before each one the bridge checks the
workspace's assistant policy in the replica's definitions, which only
narrows what the member could reach. Answers are inert data: values with
display text the bridge formatted, never markup.

| Operation | What it does |
| --- | --- |
| `describe` | The exposed objects with the fields the member reads, the offered quick actions and whether records have a timeline, with the metadata version. Ask again when it moves. |
| `search` | Search over the exposed objects, or one (`object`), at most 20 results. |
| `get` | One record's readable values, each with a display value. |
| `list` | Records of one object, with at most 5 typed `conditions` and one `sort`, 50 a page with a `cursor`. |
| `timeline` | A record's Activity timeline, paged with a `cursor`. |
| `actions` | The quick actions offered on an object or a record. |
| `create`, `update`, `run_action` | Prepare a change and answer with a confirmation. |
| `commit` | Makes a prepared change, with the confirmation's token only. |
| `on_screen` | The record the app shows, by id, when its object is exposed. |

A `list` condition is `{"test": ..., "field": ..., "value": ...}` with the
test `equals`, `not_equals`, `contains`, `before`, `after`, `between` (with
`from` and `to`) or `is_empty`. The bridge compiles conditions into the
record query language; never send query text. Delete, owner changes,
sharing, bulk changes and metadata changes are not offered.

### Writes: prepare, confirm, commit

`create`, `update` and `run_action` run the save path as a dry run and
answer with a `Confirmation`: the object's label, the record's name for an
update or a quick action, each field the request sets with its label and
new display value (not what a before-save automation adds when the change
is saved), and a `token`. Show it to the member with the platform's own
confirmation, every time, then send `commit` with the token. There is no
way to skip the confirmation, and nothing writes without a token.

A token is single use, lives two minutes and is bound to that exact change,
the record's version and the metadata version. `commit` refuses
`assistant.confirmation_invalid` (used, expired or unknown) and
`assistant.confirmation_stale` (the record or the definitions moved): ask
the member again. Writes record the assistant as the source, and the
device's push marks them so the server checks them against its current
policy; a write it no longer allows comes back as `assistant.not_allowed`,
like any write the server refuses.

### Errors

An error answer has a `code`, a `message` to speak or show as it is, and
for `assistant.invalid` the failing `fields` with their labels and
messages. Branch on the code; never compose a message.

| Code | When |
| --- | --- |
| `assistant.signed_out` | No workspace on the device, or a sign-out or wipe in progress. |
| `assistant.locked` | Past the offline lease. |
| `assistant.unavailable` | The key or storage cannot be opened. |
| `assistant.device_locked` | The device is locked. |
| `assistant.disabled` | Assistant access is off for the workspace or on this device. |
| `assistant.not_found` | No such record, or one the member cannot read: the same answer. |
| `assistant.object_not_exposed` | The policy does not expose the object, or the member cannot read it. |
| `assistant.not_writable` | The policy does not let assistants write the object. |
| `assistant.action_not_offered` | The policy does not offer the quick action. |
| `assistant.not_permitted` | The member may not make this change. |
| `assistant.invalid` | The request or a value is not valid. |
| `assistant.confirmation_invalid`, `assistant.confirmation_stale` | See above. |
| `assistant.not_allowed` | The server's policy refused a pushed write. |
| `assistant.failed` | Anything else. |

### The member's settings on the device

`DeviceAssistantSettings` holds the member's choice on the device, kept
with the stored session: `assistant_access` (on by default; off answers
`assistant.disabled`) and `indexing` (off until the member turns it on).
The shell changes them with `Controller::set_assistant_settings`.

### The index stream

A plugin that keeps the OS's semantic or search index takes
`bridge.index_stream()` and applies its updates, and nothing else, to the
index:

| Update | Apply it by |
| --- | --- |
| `upsert (entry)` | Adding the entry, or replacing the one for the same record. |
| `remove (workspace, object, record)` | Removing one entry. |
| `remove_object (workspace, object)` | Removing the object's entries. |
| `remove_workspace (workspace)` | Removing the workspace's entries. |
| `rebuild (workspace)` | Removing the workspace's entries; the `upsert` updates that follow are what it holds. |
| `refresh (workspace, expires_at)` | Moving every entry's expiry of the workspace. |

Entries are already filtered: indexing needs the workspace switch, the
object's indexable setting and the member's `indexing` setting, and holds
only the record's id, its object's label, its name unless the policy
excludes it, and the readable fields the policy does not exclude. Group
entries by `workspace` (a domain identifier on iOS, a namespace on
Android) and set each entry's expiry to `expires_at`, the offline lease
length from when it was written; `refresh` moves it after each sync. A
lease that locks keeps the index. Sign-out and wipe remove the workspace's
entries before its replica goes.

At each launch, after the shell opened what it holds, call
`bridge.sweep(&indexed)` with the workspaces the index holds entries for.
Remove every workspace it lists, and every entry that expired before
`remove_expired_before`.

On-screen awareness uses `on_screen` and ids only. Describe the activity
with the record's name only when the object is indexable, and never mark
it as eligible for public indexing.

### The reference harness

`apps/assistant-harness` drives the assistant bridge with no phone, and
is the conformance check native assistant plugins are built against
([ADR 0034](../adr/0034-assistant-bridge.md), slice 4). It starts a
workspace server on a loopback port, signs a device in, syncs it into an
encrypted SQLite replica, and sends each request through `call_json` as
the JSON bytes a plugin would. Time moves only when a script moves the
harness's clock, which is both the confirmation token's clock and the
replica's trusted clock for the offline lease.

```sh
cargo run --locked -p assistant-harness -- run --assistant both
cargo run --locked -p assistant-harness -- run tests/assistant-harness/04-tokens.json
cargo run --locked -p assistant-harness -- export --assistant both --out harness-export
cargo run --locked -p assistant-harness -- session --assistant gemini
cargo run --locked -p assistant-harness -- schema
```

Scripts are JSON files in `tests/assistant-harness/`, in the
`assistant-harness.v1` format. Each step does one thing and yields one
document, which `expect` checks with JSON Pointers:

```json
{"note": "a used token is refused",
 "call": {"operation": {"name": "commit", "token": "${first}"}},
 "expect": {"error": "assistant.confirmation_invalid",
            "message": "That confirmation is no longer valid. Ask again to make the change."}}
```

| Step | What it does |
| --- | --- |
| `call` | Sends `operation`, with `contract`, `assistant` and `device_unlocked` filled in unless given, or `raw` bytes. `malformed: true` marks a request the contract file must refuse; the bridge must answer it `assistant.invalid`. |
| `world` | `sync`, `push_queue`, `begin_sign_out`, `sign_out`, `wipe`, `sign_in`, `storage_unavailable`, `device_settings`, `set_switch`, `set_policy`, `relabel`, `server_update`, `server_record`, `server_history`, `device_history`, `web` (a web-shell request), `set_offline_limit`, `advance_clock` and `check_lease`. |
| `index` | `subscribe` to the index stream, `drain` what is ready (`{"updates": [...], "refreshes": n}`), or `sweep` for the workspaces an OS index holds. |

`expect` takes `kind` (the result's), `error` and `message` (the code and
the sentence spoken), `equals`, `matches` (objects need only the keys
given), `includes` and `excludes` (an array element that matches),
`length`, `present`, `absent`, `never_contains`, `kinds` (the index
updates' kinds, in order) and `same_as` (a document an earlier step kept
with `save_document`). `save` keeps a value as a variable, used as
`${name}`: every script starts with `workspace`, `other_workspace`,
`member`, `device`, `assistant`, `other_assistant`, `offline_limit` and
the reference records `acme`, `hidden` (a colleague's the member cannot
read) and `vault` (in an object the policy does not expose). The world's
objects and fields are described at the top of
`apps/assistant-harness/src/world.rs`.

On every call the harness also checks the request and the answer against
the contract file, and that an error's message is its code's sentence or
one of its documented forms, with no id, hidden value or code in it. A run
of the whole suite fails if the scripts together missed an operation, a
condition test, a result kind, an error code or its sentence, a write kind
prepared or committed, an index update kind or a world action.

#### Replaying it in a native plugin's tests

A Swift or Kotlin plugin's own tests replay the suite through their bridge
binding, without re-implementing any of it:

1. **Export.** `assistant-harness export --assistant both --out DIR`
   writes `assistant.v1.schema.json`, the scripts, and
   `transcripts/{script}.{assistant}.json` for each script and assistant:
   the variables, and for each step the step with its variables resolved,
   the exact `request` bytes and the `document` the bridge answered.
2. **Decode.** Feed every `document` of a call step to the binding's
   answer decoding and check that it maps the result kinds onto the
   platform's types, passes `message` through unchanged and branches only
   on `code`. Ids, tokens and times differ between runs, so compare the
   shape and the fixed values, not the ids.
3. **Encode.** For each intent or function the plugin declares, build the
   request from the platform's parameters and check it against the
   transcript's `request` and against the contract file.
4. **Live.** Run `assistant-harness session`, which prints the
   variables, then reads steps (the script format, one JSON object a line)
   on standard input and answers each with
   `{"ok": true, "document": ..., "request": ...}` or
   `{"ok": false, "error": "..."}`. A test that routes its binding's
   `call_json` through `{"call": {"raw": "<request>"}}` steps drives the
   reference world from Swift or Kotlin, and can replay a script's world
   and index steps in between.

## Plugins an app adds

The shell names its own plugins (`device-keystore`, `device-browser`,
`device-push` and, in debug builds, `device-route-probe`). An app crate
built on the shell can link more native plugins without the shell naming
them. It depends on the `device-shell` library with its `entry-point`
feature off (the shell's own `app::run`, its Tauri configuration and its
web build), declares its own mobile entry point with its own Tauri
configuration, and builds the app with `device_shell::app::AppBuilder`:

```rust
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let built = PluginDeclaration::new("device-example", &["device.route_context"])
        .map_err(|error| error.to_string())
        .and_then(|declaration| {
            AppPlugin::new(declaration, example::init(), |app, grant| {
                let routes = grant.route_context().map_err(|error| error.to_string())?;
                example::follow(app, routes);
                Ok(())
            })
            .and_then(|plugin| AppBuilder::new().plugin(plugin))
            .map_err(|error| error.to_string())
        });
    match built {
        Ok(builder) => builder.run(tauri::generate_context!()),
        Err(error) => eprintln!("the app could not start: {error}"),
    }
}
```

- **The plugin** is registered with Tauri before the app starts, after the
  shell's own. Its declaration names it: a declaration for another plugin
  is refused (`device.plugin_name_mismatch`), as is a name the shell uses
  (`device.plugin_reserved`) or one added twice (`device.plugin_duplicate`).
- **The start function** runs once, after the controller has reopened what
  the device holds, with the grant the controller builds from the
  declaration: exactly what it names, as for the shell's own plugins. A
  plugin that cannot start is logged and left out; the app goes on.
- **Nothing widens.** An extra plugin has the same local capabilities as
  any other, and the same limits: the web view reaches none of them, and
  records are read through the engine as the member.

## The route probe

`apps/device-shell/src-tauri/route-probe` is the reference: a debug-build
test plugin that declares `device.route_context` and records each route as
ids. Its Swift and Kotlin halves write a trail in the app's temporary
directory. The desktop tests drive a route through the `limiara://` scheme
to it, and the `ios` and `android` workflows ask a debug build for a
simulated route by creating `simulate-route` in that directory, then read
the trail from the simulator's container and the emulator.
