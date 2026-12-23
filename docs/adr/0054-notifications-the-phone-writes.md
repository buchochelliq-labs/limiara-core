# 0054: Notifications the phone writes, and the visit in progress on the lock screen

<!-- cspell:words Visita curso trabalho começa dentro minuto minutos próximo Notificações neste Mostrar ecrã bloqueado Avisar antes Nunca indicam registo pessoa local -->

## Status

Proposed (2026-12-23). A design only: nothing in it is built. Amends
ADR 0030 (content-free pushes) and ADR 0041 (§8 notifications, §13 the
arrival prompt, §17 "Later on iOS"). Builds on ADR 0024 (the replica, the
lease and wipe), ADR 0034 §7 (copies outside the replica's protection)
and ADR 0042 (languages). Issue #364.

Decided by the product owner (2026-12-23):

- **The phone may raise notifications it writes itself:** scheduled on
  the device, with no server, in the member's language, with no client,
  address or record name. A push still carries nothing (ADR 0030).
- **A Live Activity for the visit in progress, built first,** showing
  only "Visit in progress" and the elapsed time, from Start to Done,
  updated on the device only.
- **A reminder before the next visit, built second:** 30 minutes before
  by default, 60 at most, time-sensitive, as the arrival prompt is. It
  only opens the app.
- **iPhone only, and the minimum iOS version stays.**
- **Off until the member turns it on,** per device; an administrator
  cannot. With or without a server it behaves the same.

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
capabilities, named, declared and granted as `device.arrival` is
(ADR 0041 §13):

- **`device.activity`:** show one *activity in progress*: a label and a
  start time, on the lock screen and in the Dynamic Island.
- **`device.notices`:** schedule, replace and clear *local notices*: a
  text and a time each.

Each also answers its state: `ready`, `off_in_system` (the member refused
it in iOS) or `unavailable` (Android, desktop, or an iOS too old).

Native code maps these onto ActivityKit and the notification centre and
back. It holds no rule, reads no record and contains no text of its own:
the words visit, job and client do not appear in it.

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

Each carries its texts by language (§8). Installing refuses a declaration
whose object or fields are not the plugin's own, whose `since` or
`before` is not a date-and-time field, or whose text holds anything but
the `{minutes}` argument. **No text can name a record, because no text
has a merge field.** The declarations are inert: they grant nothing.

`platform-device` decides everything in Rust, reading the replica as the
member: which of the member's own records (`owner = $me`) match, and so
what to hand the native half. Start and Done stay the visit's ordinary
quick actions; nothing here changes a record.

### 3. What is handed to iOS

| | Handed to iOS | Never |
| --- | --- | --- |
| Activity | The label, the start time, a random token | Any id, name, address or status |
| Notice | The text, the time it fires, a random token | The same |

- **Tokens mean nothing.** Each is random and made anew every time, and
  nothing links one to a record: renewing clears and writes the whole
  set.
- **All of it is removed** on sign-out, wipe, a locked lease, opening
  another workspace, the member switching the feature off, and the plugin
  being disabled; and for one record, when it is done, cancelled, moved,
  deleted, reassigned or no longer readable. The replica's change feed
  drives this (`workspace_cleared`, `workspace_locked`, `removed`,
  `object_removed`).
- **A lease that runs out while the app is not running** cannot run code.
  So no notice is scheduled to fire after the lease's expiry, and the
  activity is ended when the app next runs. Until then it shows a label
  and a timer, and iOS ends it within 8 hours (§4).
- **What a fire time reveals.** iOS holds, for a day or two, times at
  which this member has something to do. It names no one and no place,
  it is in the OS's own storage for this app, and without it there is no
  reminder with the app closed. This is accepted.

### 4. The activity in progress

- **Start.** When the member taps Start with the setting on, the activity
  starts with the declaration's label and the record's `since` time. The
  app is in the foreground then, which iOS requires for starting one.
- **The timer** is drawn by iOS from the start time, so it needs no
  updates and stays right when the app is suspended or closed.
- **End.** Done ends it at once, as do the removals of §3.
- **Two records in progress.** One activity, for the earliest started.
  When that one ends, the same activity is updated to the next, which
  works in the background. Refusing a second Start would be a business
  rule; two identical unnamed timers would say nothing.
- **Apple's limit.** iOS ends an activity after 8 hours and keeps it on
  the lock screen for up to 4 more. If the record is still in progress
  the next time the app is opened, the activity starts again with the
  same start time.
- **Reconciling.** At launch, on coming to the foreground and after each
  sync, the app compares the activity iOS holds with the replica: it ends
  one that is no longer true and starts or updates one that is.
- **Offline** changes nothing: all of it is local.

### 5. The reminder

- **Which records.** The member's own, matching the declaration's `when`,
  whose `before` time is in the next 48 hours, soonest first, **8 at
  most**. iOS keeps about 64 pending notices per app; this stays well
  under, with room for other declarations.
- **When.** The lead time before `before`: 30 minutes by default, and the
  member picks 10, 15, 30, 45 or 60. Apple's guidance keeps time-sensitive
  to what happens within the hour, hence the bound.
- **Not raised** for a record that left `when` (started, done, cancelled),
  nor when the fire time has already passed: a visit made 10 minutes
  ahead gets none, since "in 30 minutes" would be false.
- **One per time.** Records that share a fire time share one notice.
- **Renewed** whenever the set could change: a change to the object in
  the replica, launch, foreground, each sync (a silent push's included),
  a change of the setting, the lead time or the language. Renewing clears
  this capability's notices and writes the set again.
- **A phone not opened for two days** runs out of reminders. Accepted:
  the member opens Today daily.
- **Shown** on the lock screen, as a banner, and in the app if it is
  open, with the default sound and no badge. The text is the whole
  notice; there is no title beyond the app's name and no button.
- **Time-sensitive,** as the arrival prompt is and nothing else. On
  iOS 14, or when the member switches time-sensitive off in iOS, it
  arrives as an ordinary notice.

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
- **An explanation first,** then the iOS question. Turning the reminder
  on explains what will be shown and that it names no one, then asks for
  the notification permission, once. The activity needs no permission;
  iOS has its own Live Activities switch for the app.
- **Refused in iOS:** the switch stays off and says where to allow it in
  the Settings app. The app does not ask again by itself.
- **Not available:** on Android, and on an iOS too old, the switch is
  not shown.
- **iOS versions.** The minimum stays iOS 14, with newer APIs behind
  `#available`. Time-sensitive needs iOS 15 and the Live Activity 16.1.
  The Dynamic Island exists on iPhone 14 Pro and later; other iPhones
  show the lock screen only.
- **An administrator** cannot turn either on. Disabling the plugin,
  revoking the device or a wipe removes everything, as §3 says.

### 8. Strings

Whole sentences, in ICU MessageFormat with CLDR plurals (ADR 0042), never
joined pieces. The plugin's:

| Key | English | pt-PT |
| --- | --- | --- |
| Activity label | Visit in progress | Visita em curso |
| Activity switch | Show the visit in progress on the lock screen | Mostrar a visita em curso no ecrã bloqueado |
| Reminder switch | Remind me before my next job | Avisar-me antes do próximo trabalho |
| Reminder text | `{minutes, plural, one {Your next job starts in # minute} other {Your next job starts in # minutes}}` | `{minutes, plural, one {O seu próximo trabalho começa dentro de # minuto} other {O seu próximo trabalho começa dentro de # minutos}}` |

The shell's name no business object:

| English | pt-PT |
| --- | --- |
| Notifications on this iPhone | Notificações neste iPhone |
| They never name a person, a place or a record. | Nunca indicam uma pessoa, um local ou um registo. |
| `{minutes, plural, one {# minute before} other {# minutes before}}` | `{minutes, plural, one {# minuto antes} other {# minutos antes}}` |

### 9. The native project

The Live Activity's view must live in a **widget extension**, a second
target with its own bundle identifier, `app.limiara.shell.activity`. Its
Swift is committed; a script adds the target to the `project.yml` that
`cargo tauri ios init` writes and runs XcodeGen again, as
`scripts/ios-settings-bundle.sh` does. The extension holds one view of a
label and a date, targets iOS 16.1 and carries no entitlement. The app's
`Info.ios.plist` gains `NSSupportsLiveActivities`; the reminder adds the
time-sensitive entitlement to `Entitlements.ios.plist`.
`scripts/check-ios-release-build.sh` then also checks the extension: its
identifier, its versions equal to the app's, and its signature.

**What the account holder does, with the Live Activity:**

1. In the Apple Developer portal, register a second App ID, explicit,
   `app.limiara.shell.activity`, with no capability. It needs no record
   in App Store Connect: it ships inside the app.
2. With automatic signing, nothing in GitHub.
3. With manual signing, create an App Store Connect provisioning profile
   for that App ID with the same distribution certificate, and add it to
   the `testflight` environment as the secret
   `IOS_ACTIVITY_EXTENSION_PROFILE_BASE64`. Manual signing becomes four
   secrets or none.

**With the reminder** (or the arrival prompt, whichever lands first):

4. On the App ID `app.limiara.shell`, enable **Time Sensitive
   Notifications**.
5. With manual signing, create the app's profile again and replace
   `IOS_APP_STORE_PROFILE_BASE64`: a profile made before the capability
   does not carry it.

The build PRs update `docs/operations/testflight.md`, whose "Leave every
other capability off" line and secrets tables change with these steps.

### 10. Testing

- **Rust, here:** the manifest checks; which record the activity is for;
  which notices are written (window, cap, lead bounds, shared times, the
  lease bound); clearing on each feed event of §3; the rendered text per
  language and plural; and, against an exact set, that what reaches the
  native port is a text, times and a token only.
- **TypeScript, here:** the settings in each state (off, refused, not
  available) at 390 points wide, and both catalogues.
- **CI's iOS simulator:** the extension builds and is embedded; a notice
  written through the plugin is pending with the expected text and is
  gone after a clear; an activity is listed and ended.
- **A real iPhone only:** the lock screen and Dynamic Island; delivery
  with the app closed and after a restart; breaking through a Focus; the
  8-hour end; a force-quit app; a distribution-signed build.

### 11. Build order

1. **The Live Activity** (#364): `device-notices` with `device.activity`,
   `[[progress_activities]]`, the extension and its signing, the setting.
2. **The reminder:** `device.notices`, `[[reminders]]`, time-sensitive,
   the lead time.

The arrival prompt (#367) is built separately and will raise its closed-app
question through `device.notices` once that exists.

## Deferred

- **The client's name** in the reminder and the activity: a per-device
  opt-in the workspace must allow, never a masked value.
- **Action buttons** on a notice (On my way, Start), which would need the
  device unlocked.
- **A next-visit widget** (ADR 0041 §17), which can share the extension.
- **Android.**
- **CarPlay.**
- **A "new visit today" notice** after a sync brings one.

## Alternatives considered

- **Updating the activity by push.** It puts the visit's state on the
  push service and needs a server.
- **Field service code in the shell.** Against the rule that native code
  names no business object.
- **A record id in the notice,** to open the visit directly. It leaves an
  id outside the replica; Today already shows the next visit.

## Open questions

- **A workspace switch to forbid them,** beyond the capability's grant.
  Recommended: none now, since nothing of the workspace is shown; add it
  with the client's name.
- **Lead time per device or per member.** Recommended: per device now,
  as the arrival prompt's radius is.
- **A stale activity.** From iOS 16.2 an activity can carry a stale date.
  Recommended: set it to the lease's expiry and show the app's name only
  once stale, if the device test shows it works with the app closed.

## Unverified

- That time-sensitive needs only the App ID capability and no approval:
  inferred; the entitlement's own page could not be opened.
- Which notices iOS drops past its cap of about 64. The design never
  nears it.
- That automatic signing registers the extension's App ID and profile by
  itself, and that Tauri's manual signing accepts a second profile; step
  1 above avoids relying on the first, and the first signed run confirms
  both.
- That an extension may target a newer iOS than its app.
- Whether a force-quit ends a Live Activity.

## References

Apple's documentation, read 2026-12-23:

- [Displaying live data with Live Activities](https://developer.apple.com/documentation/activitykit/displaying-live-data-with-live-activities)
- [Scheduling a notification locally from your app](https://developer.apple.com/documentation/usernotifications/scheduling-a-notification-locally-from-your-app)
- [`timeSensitive`](https://developer.apple.com/documentation/usernotifications/unnotificationinterruptionlevel/timesensitive)
- [Managing notifications](https://developer.apple.com/design/human-interface-guidelines/managing-notifications)
