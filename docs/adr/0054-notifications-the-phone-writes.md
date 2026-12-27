# 0054: Notifications the phone writes, and the visit in progress on the lock screen

## Status

Accepted (2026-12-23), built: §2's `device.arrival` clause came with the
arrival prompt (#367, ADR 0041 §13), the activity in progress with #364,
and the reminder after it (see "As built" below). Neither is checked on
an iPhone yet. Amends
ADR 0030 (content-free pushes), ADR 0041 (§8, §13, §17) and ADR 0024
("Standalone workspaces", §2 below). Builds on ADR 0034 §7 and ADR 0042.
Issue #364.

As built (2026-12-23): both halves of §11. The activity in progress
(#364): `device.activity` in the `device-notices` plugin,
`[[progress_activities]]`, Field Service's declaration, the setting, the
widget extension and its signing. The reminder: `device.notices` in the
same plugin, `[[reminders]]`, Field Service's declaration, the setting
and the time-sensitive entitlement. See [As built](#as-built) for what differs from
the text below and what is not yet checked.

Amended (2026-12-25, #539), decided by the product owner: the live view
also shows while the member is **on the way** to a visit, before it is in
progress. See [Amendment: on the way](#amendment-on-the-way-2026-12-25).

Decided by the product owner (2026-12-23): the phone may raise
notifications it writes itself, with no client, address or record name,
while a push still carries nothing; a Live Activity for the visit in
progress first, then a time-sensitive reminder before the next visit;
iPhone only, off until the member turns each on, with or without a server.

## Context

ADR 0030 rejected "visible notifications with text" because a push with
text puts workspace data on the push service's servers and on the lock
screen. That was about pushes. A notification the phone schedules for
itself passes through no server, and its text is the phone's to choose.
ADR 0041 §13 already relies on this for the arrival prompt, and §17 names
the Live Activity in one paragraph.

Two limits shape it. Whatever is handed to iOS sits outside the encrypted
replica, as the OS index does (ADR 0034 §7). And the shell and its native
code are domain-neutral: they may not know what a visit is.

## Decision

### 1. Pushes are unchanged

A push carries the workspace id and nothing else, and no push ever
updates a Live Activity or shows text (ADR 0030 §1). With a server, the
silent push wakes the phone, it syncs, and the phone then renews its own
reminders (§5) and activity (§4). A workspace with no server receives no
push and needs none: its visits change only in the app.

### 2. Two generic capabilities, and what the plugin declares

The shell gains one native plugin, `device-notices`, with two local
capabilities:

- **`device.activity`:** show one *activity in progress*: a label and a
  start time, on the lock screen and in the Dynamic Island.
- **`device.notices`:** write and clear *local notices*: a text and a
  time each, with no button.

Each answers its state: `ready`, `off_in_system` (off in iOS's settings)
or `unavailable` (Android, desktop, iPad for now, or an iOS too old).

Native code maps these onto ActivityKit and the notification centre and
back. It holds no rule, reads no record and contains no text of its own:
the words visit, job and client do not appear in it. It uses no App
Group, no shared container, no `userInfo`, no category and no thread id,
and logs no text and no time.

**A local workspace grants them.** ADR 0024 says a standalone app grants
no local capability. This ADR amends that rule and its test: a local
workspace grants the local capabilities that reach no record and no
network, which are `device.activity`, `device.notices` and
`device.arrival`, and still only after the member's opt-in on that device
(§7). Every other capability stays withheld there.
ADR 0041 §10 adds a fourth, `device.map`: its holder is handed numbered
pins the shell read as the owner, no record and no id, and draws them only
while the member has the map open. It does reach a network: the phone asks
Apple for the picture of the area shown, and sends no pin or label with it.
It has no opt-in of its own, because opening the map is the member's act
each time.

What they mean for field service is plugin metadata, shaped like
`[[arrival_prompts]]` (#367):

```toml
[[progress_activities]]
name = "visit_in_progress"
object = "visit"
when = { field = "status", values = ["in_progress"] }
since = "started_at"

[[reminders]]
name = "next_visit"
object = "visit"
before = "scheduled_start"
when = { field = "status", values = ["scheduled", "on_the_way"] }
```

- **Installing a plugin, or a new version of it, checks** that the object and fields are the
  plugin's own, that `since` and `before` are date-and-time fields, that
  `when` names values the field offers, and that a plugin declares at
  most two of each.
- **The texts are a kind of their own** (§8), apart from ADR 0042's
  labels: a message with a closed argument set and a length limit of 120
  characters, checked at install and with each new version. A reminder's text takes
  `{minutes}` only, with plural forms; an activity's label takes no
  argument, and its arrival text takes `{time}` only. **No text can name a record, because no text has a merge
  field.**
- **A workspace cannot relabel them:** an override would put text a
  workspace wrote on lock screens.
- **Plugins only.** Objects a workspace makes may declare neither for
  now; that comes with the client's name (Deferred).
- The declarations are inert: they grant nothing.

`platform-device` decides everything in Rust, reading the replica as the
member: which of the member's own records (`owner = $me`) match, and so
what to hand the native half. A `since` or `before` the member may not
read gives no activity and no notice. Start and Done stay the visit's
ordinary quick actions; nothing here changes a record.

### 3. What is handed to iOS

| | Handed to iOS | Never |
| --- | --- | --- |
| Activity | The label, the start time, about when the member arrives once they asked for a route (iOS 16.2, [amendment](#the-arrival-time)), its stale date (that arrival, or the time the lease runs out; iOS 16.2), a random token | Any id, name, address or status |
| Notice | The text, the time it fires, a random token | The same |

- **Removed while the app runs.** Everything is cleared, delivered
  notices as well as pending ones, on sign-out, wipe, a locked lease,
  opening another workspace, the member switching the feature off, and
  the plugin being disabled; and for one record, when it is done,
  cancelled, moved, deleted, reassigned or no longer readable. The
  replica's change feed drives this. A delivered reminder is removed at
  the next renewal after its visit's time.
- **When the app is not running,** nothing can be removed. A wipe, a
  revocation, a reassignment, a cancellation or a move is acted on only
  when the app next runs and sees the change. With a server, a silent
  push is best effort: it wakes the app, which syncs and clears; it does
  nothing for a force-quit app, an offline phone or a standalone
  workspace. **The residual is accepted:** at most the pending notices of
  §5, which name nothing, and the activity for up to 12 hours (8 active,
  then up to 4 on the lock screen).
- **The lease.** No notice is scheduled to fire after the lease's expiry.
  It rarely bites: the lease outlasts the window.
- **What it reveals.** The label and timer show anyone holding the locked
  phone that the member is on a job and since when. A fire time shows
  that the member has something to do then. Neither names a person or a
  place, and without them there is no feature. This is accepted.
- **Other screens.** Under iOS's own rules the label, timer and reminder
  may also appear on the member's paired screens (a watch, a car's
  display, a mirrored Mac, StandBy, the always-on display), with no more
  content. Device backups may hold pending notices.

### 4. The activity in progress

- **Start.** iOS starts an activity only with the app in the foreground:
  on the Start tap, at launch, or on coming forward. A visit started
  elsewhere (the web, the arrival prompt, the assistant) gets its
  activity when the app next comes forward, never from the background.
- **The timer** is drawn by iOS from the record's `since` time, so it
  needs no updates. A `since` in the future counts as now. It is display
  only, not time tracking.
- **End.** Done ends it at once, as do the removals of §3.
- **Two records in progress.** One activity, for the earliest started;
  when that one ends, the same activity is updated to the next.
- **Apple's limit.** iOS ends an activity after 8 hours and keeps it on
  the lock screen for up to 4 more. If the record is still in progress
  when the app next comes forward, it starts again with the same start
  time.
- **Reconciling.** At launch, on coming forward and after each sync, the
  app compares the activity iOS holds with the replica: it ends one that
  is no longer true, and in the foreground starts one that is.

### 5. The reminder

- **Which records.** The member's own, matching `when`, whose `before`
  time is in the next 7 days, soonest first. **At most 8 notices are
  pending for the whole capability,** across every declaration.
- **When.** The lead time before `before`: 30 minutes by default, and the
  member picks 10, 15, 30, 45 or 60 (proposed). Apple's guidance keeps
  time-sensitive to what happens within the hour, hence the bound.
- **Not raised** for a record that left `when` (started, done, cancelled),
  nor when the fire time has already passed: a visit made 10 minutes
  ahead gets none, since "in 30 minutes" would be false.
- **One per time.** Records that share a fire time share one notice.
- **Renewed** whenever the set could change: a change to the object in
  the replica, launch, coming forward, each sync (a silent push's
  included), the OS background refresh where the app has one, and a
  change of the setting, the lead time or the language. Renewing clears
  the capability's notices and writes the set again.
- **The limit.** A phone not opened for more than 7 days gets no
  reminder, nor one for a ninth visit until the app next runs.
- **Shown** on the lock screen, as a banner, and in the app if it is
  open, with the default sound and no badge. The text is the whole
  notice; there is no title beyond the app's name and no button.
- **Time-sensitive,** through the iOS Time Sensitive capability, as the
  arrival prompt is and nothing else. On iOS 14, or when the member
  switches it off in iOS, it arrives as an ordinary notice.
- **Not the arrival prompt.** A notice here has no button, so it does not
  carry the arrival prompt: #367 raises its own through `device.arrival`,
  where Start needs the phone unlocked.

### 6. With the phone locked

Tapping a reminder or the activity makes iOS ask for the unlock, then
opens the app at the home of the app that lists the object (Today). No
record is read before that: a local workspace's files cannot be opened
while the phone is locked (ADR 0024), and the tap carries no record.
Lock-screen previews are the member's iOS setting, which an app cannot
force; the text names nothing either way.

### 7. Turning it on

- **Per device, off by default,** in the phone's settings beside the
  arrival prompt: one switch per declaration, labelled by the plugin, and
  the lead time under the reminder.
- **Kept per member and workspace** on the device, so a second person who
  signs in on a shared phone starts with everything off.
- **An explanation first,** then iOS's question. Turning the reminder on
  explains what will be shown and that it names no one, then asks for the
  notification permission, once. The activity needs none; iOS itself asks
  Allow or Don't Allow on the first one.
- **Off in iOS** (`off_in_system`), for notifications and Live Activities
  alike: the switch says so and where to change it in the Settings app.
  Nothing prompts again.
- **Not available:** on Android, iPad and an iOS too old, the switch is
  not shown.
- **iOS versions.** The minimum stays iOS 14, with newer APIs behind
  `#available`. Time-sensitive needs iOS 15 and the Live Activity 16.1.
  The Dynamic Island exists on iPhone 14 Pro and later; other iPhones
  show the lock screen only.
- **An administrator** cannot turn either on.

### 8. Strings

Whole sentences with CLDR plurals, never joined pieces. English drafts
follow; the pt-PT ones are unreviewed drafts, settled in the catalogues
by the build PRs.

- Plugin: "Visit in progress"; "Show the visit in progress on the lock
  screen"; "Remind me before my next job";
  `{minutes, plural, one {Your next job starts in # minute} other {Your next job starts in # minutes}}`.
- Shell, naming no business object: "Notifications on this iPhone";
  "They never name a person, a place or a record.";
  `{minutes, plural, one {# minute before} other {# minutes before}}`;
  "Off in the Settings app. Turn it on there for Limiara."

### 9. The native project

The Live Activity's view must live in a **widget extension**, a second
target with its own bundle identifier, `app.limiara.shell.activity`. Its
Swift is committed; a script adds the target to the `project.yml` that
`cargo tauri ios init` writes and runs XcodeGen again, as
`scripts/ios-settings-bundle.sh` does. The extension holds one view of a
label and a date and targets iOS 16.1. The app's `Info.ios.plist` gains
`NSSupportsLiveActivities`, and the reminder adds the Time Sensitive key
to `Entitlements.ios.plist`. `scripts/check-ios-release-build.sh` then
also checks the extension's identifier, versions and signature.

The account holder registers a second App ID for the extension and, with
manual signing, adds its profile as one more `testflight` secret; the
reminder needs Time Sensitive Notifications enabled on the app's App ID.
The build PRs give the steps and update `docs/operations/testflight.md`.

### 10. Testing

- **Rust, here:** the manifest and text checks; which record and notices are chosen (window, cap, shared times, lease, an unreadable field); clearing pending and delivered on each feed event; the standalone grant; the setting per member; an exact set of what reaches the native port.
- **TypeScript, here:** the settings in each state (off, off in iOS, not available, too old an iOS) at 390 points wide.
- **CI's iOS simulator:** the extension is embedded; a notice is pending, then gone after a clear; an activity is listed and ended.
- **A real iPhone only:** lock screen, Dynamic Island, the app closed or force-quit, a Focus, the 8-hour end, a signed build.

### 11. Build order

1. **The Live Activity** (#364): `device-notices` with `device.activity`,
   `[[progress_activities]]`, the extension and its signing, the setting.
2. **The reminder:** `device.notices`, `[[reminders]]`, time-sensitive,
   the lead time.

## As built

### The activity in progress (#364), 2026-12-23

- **What iOS is handed** is the label, the start time and a random token,
  as the activity's content state, and, from iOS 16.2, the moment the
  workspace's lease runs out as the activity's stale date (none for a
  workspace that lives on the phone only, which has no lease). Its
  attributes are empty, so the one activity can move on to the next
  record. The token is 16 random bytes,
  new for each record shown and kept in memory only. The activity is
  requested without a push type.
- **The setting** is a list of the declarations the member turned on,
  kept with the signed-in session or with the local workspace's entry on
  the device, never in the workspace and never in a backup. Signing out
  drops it.
- **The tap** opens the app with a URL of the extension's own,
  `device-activity://open`, which names nothing; the app registers no
  scheme for it. The page is then told the object's API name and opens
  the home of the app that lists it.
- **The timer on the record's page** (an open question below) is built,
  from the declaration and not from any name: the device shell tells the
  page which object, which values and which start field, and the page
  shows the plugin's label and the same count. It shows in the device
  app only; a browser on the server has no route that says what a plugin
  declares, so it shows nothing there yet.
- **A failed read** of the workspace (not a locked lease) leaves the
  activity as it is; turning the setting off ends it whatever can be
  read.
- **At most 50** of the member's records in progress are read per
  declaration, and the earliest is chosen in memory: the engine does not
  order by a field without an index.
- **Once stale** (the lease ran out and the app has not said since that
  the record is still in progress), the extension shows neither the label
  nor the time: only the app's name. Each sync moves the stale date on
  with the lease. **The residual with the app closed** is then: until the
  lease runs out, the label and timer of a record that may have been
  done, reassigned or wiped elsewhere; after it, the app's name, until
  iOS takes the activity away (8 hours active, up to 4 more on the lock
  screen). On iOS 16.1, which has no stale date, and in a workspace on
  the phone only, the label and timer stay for those 12 hours at most. A
  wipe decided while the app is closed is acted on at the next launch,
  as §3 says; the stale date only bounds what the lock screen says
  meanwhile.
- **Taken off by the member.** An activity the member removes from the
  lock screen is not started again each time the app comes forward: the
  native half remembers, in memory only, the token it last asked iOS to
  show and when, and leaves that token off unless iOS's own eight hours
  had passed. It comes back with the next record, or after the app is
  started again.
- **A start in the future** counts from the moment the record is first
  shown, and keeps counting from there.
- **One refresh at a time:** a read that began before a change never
  publishes after one that began after it.
- **Not built:** the simulator test that lists and ends an
  activity (§10: CI compiles the extension and checks it is embedded);
  an explanation screen before the first switch (the page says what is
  shown beside the switch; iOS asks Allow or Don't Allow itself).
- **Minimum versions.** The app's minimum is unchanged. ActivityKit's
  calls are behind `#available(iOS 16.1, *)`, with the iOS 16.2 forms
  (`ActivityContent`) used where they exist; the extension targets iOS
  16.1. On an iPad every call answers `unavailable`.
- **Not yet checked on an iPhone or in a signed build:** everything in
  Swift. The first compile is CI's iOS simulator job. See
  `docs/plugins/device-plugins.md` and `docs/operations/testflight.md`.

### The reminder, 2026-12-23

- **What iOS is handed** for each notice is the text, the time and an
  identifier: a fixed prefix, a random token, a digest of which
  declaration the text is of (keyed by the token) and the time again. The
  token is one for the workspace on this device, not one for each notice
  (§3): 16 random bytes made when the member turns the first reminder on,
  kept with the setting and dropped with the last. It is kept because a
  launch must know the notices the last one left; it says that two
  notices are from one member and workspace, and nothing else.
- **`before` must be indexed** (§2 asks only for a date-and-time field):
  the phone reads the records soonest first, and the engine orders only
  by an indexed field.
- **The text** is one plural message over `minutes` with nothing around
  it. The number is the lead time, so it is true whenever the notice is
  shown on time. A record's time counts to the minute, as pages show it.
- **Renewing** changes only what differs (§5 says clear and write again):
  a notice with the same identifier and text is left alone, so a renewal
  cut short loses none.
- **Moments, not clock readings.** The time is a moment, handed to iOS as
  a date in UTC: summer time and another time zone do not move it.
- **A notice already shown** stays until its record's time, and goes
  sooner when the record is no longer one to be reminded of, or the lead
  time changed.
- **The setting** is kept as the activity's is, with the lead time, one
  for every declaration (§7), on this device (an open question below).
  Turning off, and a change of lead time or language, count at once from
  what was last read. An answer to iOS's question that comes after the
  member turned a reminder off, in another workspace, or after they
  signed out and in again, turns nothing on.
- **The explanation** comes before iOS's question only while iOS has
  never asked; the page always says what the notice says. A reminder that
  is on while iOS has not asked says that nothing is shown yet, with an
  action that explains and then asks.
- **The page's words** differ from §8's drafts: the page is called
  "Reminders", its lead times read "30 minutes" under "How long before",
  and no text names the app.
- **After a silent push** the app waits up to two seconds, once it has
  synced, for iOS to hold the renewed notices before it says it is done.
  A clear iOS refuses is tried again every ten seconds while the app
  runs. The native half reads its notices again after clearing them; if
  iOS lags behind its own removal, that reads as a refusal and is tried
  again too, which only an iPhone can show.
- **A tap** gives the shell the identifier only. The page opens the home
  of the app that lists the object, as for the activity; a notice of
  another workspace, or of a reminder since turned off, opens nothing.
  While the records cannot be read, as just after a cold start, the tap is
  kept and read again for up to a minute, for the activity too.
  One page at a time waits for taps: a newer request takes over from one a
  reload left behind, for the activity too. A tap in the moment between
  the reload and the new request can still be lost; the app opens all the
  same, at the page it was on.
- **The arrival prompt** gains from the same entitlement: its question is
  time-sensitive too, as it already asked to be.
- **Residuals.** A phone that was switched off at the time may show the
  notice late, when its minutes are no longer true. Two declarations at
  one time share one notice, with the words of the first by id; once its
  record goes, a notice still to come is written anew with the other's
  words, and one already shown is cleared. A phone
  not opened, and with no push, keeps what it last had (§3).
- **Not built:** the simulator test of §10 (a notice pending, then gone
  after a clear), and the OS background refresh of §5, which the app does
  not have.

## Amendment: on the way (2026-12-25)

Decided by the product owner on 25 December 2026, with mock-ups (#539):
after **On my way**, the lock screen and the Dynamic Island say "On the
way" and the time since the member set off. On **Start** it becomes "Visit
in progress". This is the first part of #539; the route (ADR 0041 §10) and
[the arrival time](#the-arrival-time) followed. Built, and not yet
checked on an iPhone.

### One activity with an earlier state

A declaration may name **one state before its own**:

```toml
[progress_activities.earlier]
when = { field = "status", values = ["on_the_way"] }
since = "set_off_at"
[progress_activities.earlier.label]
en = "On the way"
```

- **Not a second declaration.** Each declaration has its own switch, and
  two of them do not say that one follows the other. The state belongs to
  the activity that is already there, so there is one setting and one
  order. A manifest without it means what it did.
- **Checked** as the declaration is: other values of the same picklist, so
  a record is in one of the two states and never in both; a date-and-time
  field of its own, indexed because the last to enter the state is asked
  for first; and a label with no argument. It has no `setting`.
- **A state the member cannot be shown is left out alone:** the start is
  hidden from them, or their workspace's plugin has no such field yet. The
  visit in progress is shown as before.
- **In progress wins.** A record in progress is shown before any that is
  on the way, whichever began first: the member is at work there, and the
  time is a time spent. When it is done, the same activity moves on to the
  one on the way.
- **Among several on the way, the one set off to last.** This is the
  opposite of the order in progress, on purpose. A visit nobody started
  stays On the way until somebody moves it, so the earliest would be the
  one forgotten yesterday, and it would hide the one the member has just
  left for. A time in the future counts as now.
- **No gap on Start.** Each state is read on its own, so many visits left
  in one hide none in the other. On the way is read first: a visit started
  between the two reads is then in both, and shown as in progress, never
  in neither. A visit moved back from in progress in that moment can be
  missed until the read its own change asks for. What the phone is handed
  is replaced, not cleared and set: ActivityKit's update of the one
  activity. A read that began earlier never publishes later, as before.
- **A token for each state.** The record gets a new token when it moves
  on, so a member who took "On the way" off the lock screen still gets the
  visit in progress when they start it.
- **It ends** as §3 and §4 say, for the same reasons: put back, cancelled,
  done, deleted, reassigned, unreadable, a locked lease, sign-out, a wipe,
  the plugin or the setting off. The stale date is the same.
- **iOS's eight hours** count for the one activity, the way there
  included. After them it comes back when the app next comes forward.
- **Swift is unchanged.** It is handed a label, a time and a token, as
  before.

### When the member set off

A visit gains `set_off_at`, "Set off at": a date and time beside
`started_at` and `finished_at`, set by a starting automation, with
history, and as writable as they are (ADR 0041 §8, "Read-only times").

- **Set** when a save makes the visit On the way and it has none, so a
  later edit on the way changes nothing and a phone's own time stands on
  the server.
- **Cleared** when the visit is put back to Scheduled. `started_at` keeps
  the first time only; here that would show a time that is not true. A
  member who turns back at 9 and sets off again at 14 has been on the way
  since 14. The first time stays in the visit's history.
- **Kept** through Start, Done and Cancelled: when somebody set off to a
  visit that was then called off is worth knowing. A cancelled visit moved
  straight to On the way, not through Scheduled, keeps the old time; On
  my way is only offered from Scheduled.
- **One automation, not two.** One that sets and another that clears would
  each read a field the other sets, and neither would then run on a synced
  phone (ADR 0041 §8).
- **Cleared** too when a visit On the way is given to another member. The
  new one has not set off, so their phone shows nothing for it until it is
  put back to Scheduled and they tap On my way. An edit meanwhile notes
  nothing: only the change to On the way does. The same automation does
  it, and reads the status, the owner and its own field only, so it still
  runs on a synced phone.

**Workspaces that already have the plugin** get the field with the new
version, as fields always came. Its automation would not have: upgrades
never added one to an object that existed (ADR 0037 §6). They now add one
that sets **only fields the same upgrade adds**. Nobody can have changed or
deleted such an automation, so the rule that an administrator's choice
stands is kept. Where the workspace has an automation of that name, the
new one comes under a free name; where the object has as many as it may,
it is left out. Both are audited (`objects.automation.renamed`,
`objects.automation.skipped`) and named in what the installation reports.
One left out does not come with a later upgrade, because its field is no
longer new: an administrator adds it. No migration is needed. A visit
already On the way when the upgrade comes has no time, and nothing is
shown for it until it is put back and set off to again.

### Before Messages opens

On my way saves the status and then opens Messages (ADR 0041 §9). iOS
starts an activity only for an app in front, so an activity asked for
after Messages opened would wait until the member came back, perhaps
after the drive. The shell therefore reads and hands over what to show
just before it opens Messages, and waits for iOS's answer for one second
at most. Messages opens in every case: with the setting off nothing is
waited for, and a refusal or a slow answer changes nothing else.

### The setting covers both

One switch, whose words now say both: "Show on the lock screen the visit
you are on the way to or working on". The page lists each label the lock
screen may show: On the way with the time since you set off, and the visit
in progress with the time since it started.

**A yes given before carries over.** It was a yes to showing the plugin's
fixed words and a time on this phone, for the member's own visits, and
that is still all there is: two more words and another time, never a
person, a place or a record. It is seen by the same people, those who see
the phone. It does not always follow from the member's own tap: a visit's
status can be changed by others who may edit it, as a visit in progress
already could, and the phone then shows the same fixed words and a time.
The yes carries over because of what is shown, not because of who caused
it. Asking again would turn off what they chose. What it adds is said where
they made the choice, and the switch turns both off. Anything beyond the
plugin's words and times, such as the client's name, does not carry over
and needs its own yes (Deferred).

### The arrival time

Once the member has asked for the route (ADR 0041 §10), the lock screen and
the Dynamic Island also show about when they arrive: "Arrive about 10:58".
Decided by the owner on 27 December 2026. Built, and not yet seen on an
iPhone.

- **From one route, and nothing else.** The time is worked out when a route
  the member asked for is found: now, and how long it takes. **Show the
  route** again makes a new one. The phone is not located again for it, nothing
  is tracked, and a delay on the road does not move it: hence "about".
- **One place holds it:** the shell, in memory, beside the rule that decides
  what is shown (`ActivityService`). The card and the route's screen read it
  from there and the lock screen is handed it from there. It is not on the
  record, not synced and not in a log. It holds an address only to tell that
  the address changed, and no position.
  Once iOS has ended the app, neither place has a time until the route is
  shown again; the lock screen keeps the one it has until the app next runs,
  or it passes.
- **It goes** when it has passed, the address changes or can no longer be
  read, the visit starts or is put back, the member takes back their yes to
  routes, the lease runs out, or the workspace closes. Setting off again
  starts without one.
- **After it has passed, no arrival is claimed.** The activity goes back to
  "On the way" and the time since. "Late" would be a guess: the phone does
  not know where the member is. While the app runs, it takes the time away
  itself. With the app closed, iOS is expected to: the stale date it is
  handed is the arrival, and the extension leaves out an arrival that is
  stale or past whenever it is drawn. Apple does not say outright that iOS
  draws the activity again at that date with the app closed, so this is to be
  seen on an iPhone. Until it draws again, the old time would stay.
- **At most 12 hours ahead.** Only a time of the clock is shown, so on a
  longer way another day's time would look like today's. For a longer way no
  arrival is held, in the app or on the lock screen; the route is shown with
  how long and how far.
- **An answer that comes late** counts for the way it was asked for. One that
  comes when the visit is not on the way is never the time of a later one, and
  one worked out for an address that changed meanwhile is dropped: the pin the
  route leads to carries the address it was read from.
- **The lease keeps its place.** iOS takes one stale date. While an arrival
  is shown it is the arrival's, so an arrival is handed over only when the
  lease outlasts the 12 hours iOS can keep an activity. With less left, the
  lock screen shows no arrival and goes stale with the lease, as before; the
  card still says it, until the lease runs out.
- **iOS 16.1** has no stale date, so it is given no arrival: nothing would
  take it away.
- **No route, no signal or no yes:** the activity is as it was, with no empty
  space.
- **The words are the plugin's:** `[progress_activities.earlier.arrival]`,
  with `{time}` once and no other argument. iOS writes the time, as the
  phone's own clock is set. A plugin without the text shows no arrival.
- **In the Dynamic Island** the arrival takes the timer's place beside
  another symbol, since a clock time can be taken for a timer. Held open, it
  shows both.
- **An activity the version before started** can still be read: the arrival
  is optional in the activity's type.
- **What it reveals.** Anyone who sees the phone sees about when the member
  arrives somewhere, never where or to whom. The yes given before carries
  over as above: it is one more time, and only after the member asked for a
  route.
- **Android and desktop** have neither the phone's route nor the lock screen
  capability, so nothing changes there.

### Only an iPhone can show

That "Visit in progress" replaces "On the way" in place, with no second
activity and no flash; that iOS accepts an activity asked for just before
Messages opens; and how both labels fit the Dynamic Island, in English
and Portuguese. For the arrival: that it leaves the lock screen when it has
passed with the app closed, that its time follows the phone's 12- or 24-hour
clock, that it fits the Dynamic Island, what VoiceOver says, and that an
activity from the version before survives the update.

## Deferred

- **The client's name** in the reminder and the activity: a per-device
  opt-in the workspace must allow, never a masked value.
- **Action buttons** on a notice (On my way, Start).
- **A next-visit widget** (ADR 0041 §17), which can share the extension.
- **Android and iPad.**
- **A CarPlay app.** What iOS itself mirrors to a car is in §3.
- **A "new visit today" notice** after a sync brings one.

## Alternatives considered

- **Updating the activity by push.** It puts the visit's state on the
  push service and needs a server.
- **Field service code in the shell.** Against the rule that native code
  names no business object.
- **A record id in the notice,** to open the visit directly. It leaves an
  id outside the replica; Today already shows the next visit.

## Open questions

- **The standalone grant** (§2) changes a boundary of ADR 0024, for the
  owner to confirm.
- **A workspace switch to forbid them.** Recommended: none now; add it
  with the client's name.
- **Lead time per device or per member.** Recommended: per device; built
  so, for each member and workspace on it.
- **A stale activity.** Recommended: from iOS 16.2, set the stale date to
  the lease's expiry and show the app's name only once stale.
- **The same timer on the visit's page** while In progress, so the lock
  screen never shows what the app does not. Recommended: yes.

## Unverified

- That time-sensitive needs only the App ID capability and no approval.
- Which notices iOS drops past its cap of about 64 per app.
- That automatic signing registers the extension's App ID and profile,
  that Tauri's manual signing accepts a second profile, and that a script
  can add a target to Tauri's generated project.
- That an extension may target a newer iOS than its app.
- That a Live Activity without push needs no entitlement and issues no
  push token.
- Whether a force-quit ends a Live Activity, and whether tapping one on a
  locked phone asks for the unlock.
- The stale date's availability and its behaviour with the app closed.
- That pending notices sit in the OS's own storage for this app; what
  iOS mirrors to other screens; whether backups hold them.

## References

Apple's developer documentation, read 2026-12-23: ActivityKit's Live
Activities, local notifications, the time-sensitive interruption level
and the guidelines on managing notifications.
