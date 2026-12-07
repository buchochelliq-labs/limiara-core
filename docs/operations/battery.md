# Battery use on iOS

How much battery the iOS app uses for each thing a person does, and how to
check it. There are three sources, from quickest to most exact:

| Source | Where | What it gives | Exact? |
| --- | --- | --- | --- |
| The simulator estimate | Every `ios` workflow run | Each local-workspace action's processor time, wake-ups and writes, and an estimate of its battery use | An estimate from a power model |
| Power Profiler | A phone on iOS 26 or later | Measured power by subsystem over a recorded session | Measured on the phone |
| Device reports | Every phone running the app | Daily MetricKit reports per marked action, kept on the phone for 30 days | Measured by iOS |

The battery percentage itself is too coarse to show one action: a save costs
a tiny fraction of a percent. Each source therefore measures the work an
action causes, not the battery level.

## The simulator estimate in CI

`scripts/test-device-ios.sh` fills a 10,000-record local workspace in an iOS
Simulator (see ADR 0024, "Measured footprint") and, while it runs:

- the measurement (`crates/platform-device/tests/local_footprint.rs`) writes
  when each kind of action ran: saves, edits, the bin, opening records,
  lists, searches, queries, history, reopening the app, 20 locks and
  unlocks (the encrypted file is closed on lock and opened again after),
  and 30 seconds open with nothing to do;
- `scripts/rusage-sampler.py` reads the process's processor time, processor
  wake-ups and bytes written every 50 ms (`proc_pid_rusage`: a simulator
  process is one of the Mac's own processes);
- `scripts/local-workspace-energy.py` shares those out among the actions and
  turns them into energy with the power model in
  `scripts/battery-model.json`.

The job summary's **Battery (estimated)** section shows each action's cost
and, in two parts, what a day with a local workspace costs:

- **Running a local workspace:** what keeping it running costs whatever
  the person does in it: opening the app on it, each lock and unlock, and
  an hour open with nothing to do, in the model's `day.running` list. An
  hour open is budgeted at 0.5% of the battery and a day's running cost
  (30 opens, 60 locks and an hour open) at 0.5%. The idle hour is where a
  timer or a polling loop shows up, as wake-ups a second. While the phone
  is locked or the app is in the background the file is closed and the app
  suspended, so nothing should run; the Power Profiler background scenario
  below checks that on a phone.
- **Using it:** the day's saves, edits, reads, searches and queries on top
  of that. With the running cost, a busy day is budgeted at 1% of the
  battery for the app's own processing.

A check over budget is marked ⚠️ but does not fail the job: the model is not
yet calibrated against phones. The figures are uploaded with the
`local-workspace-measurement` artifact (`local-workspace-energy.json`), so a
change can be compared with earlier runs.

**What the estimate leaves out.** The screen, the radio and sync are not
in it, and the simulator runs on the Mac's processor, which is faster than
most phones'. Use it to compare changes and to catch an action whose cost
jumps, not as a phone's battery figure.

To try it on Linux, run the measurement with
`LIMIARA_FOOTPRINT_MARKS`, `LIMIARA_FOOTPRINT_PID` and
`LIMIARA_FOOTPRINT_IDLE_SECONDS` set and the sampler running. The sampler
reads `/proc` there, with context switches standing in for wake-ups, so the
figures are not comparable with the macOS ones.

## Measuring on a phone with Power Profiler

Power Profiler records a phone's power use by subsystem (processor,
display, networking) while it is used normally, without a Mac attached. It
needs iOS 26 or later.

1. Turn on Developer Mode on the phone, and install a TestFlight or
   development build of the app.
2. In **Settings → Developer → Performance Trace**, choose the **Power
   Profiler** mode.
3. Unplug the phone: power reads as zero while it charges.
4. Start the trace from Control Center, run one of the scenarios below, and
   stop it from Control Center. A trace can run for up to 10 hours.
5. Share the trace to a Mac and open it in Instruments. Note the time each
   step started so you can line it up with the trace.

Run each scenario on the same phone, with the same brightness and network,
and compare it with the previous build's trace:

| Scenario | Steps |
| --- | --- |
| Local workspace, busy | Open a local workspace with 10,000 records; save 50 new records, edit 50, search 50 times, over 15 minutes. |
| Local workspace, idle | Leave a local workspace open on a list for 30 minutes with the screen on. |
| Lock and unlock | Lock and unlock the phone 20 times with a local workspace open. |
| Sync on Wi-Fi | Sign in to a synced workspace and let a first sync of 10,000 records finish. |
| Sync on mobile data | As above, with mobile sync allowed in Settings. |
| Background | Lock the phone with a synced workspace and leave it for an hour while changes arrive on the server. |

Record the processor and networking energy for each scenario, with the
build, iOS version and phone model, in the pull request that changes them.
Those readings are also how `scripts/battery-model.json` gets calibrated:
when a phone's reading and the simulator's estimate for the same scenario
differ, adjust the model's figures and say so in the pull request.

Xcode's Energy Impact gauge (in the debug navigator, with the phone
attached) gives a quicker, rougher view while developing.

## Device reports from MetricKit

Every phone running the app measures its own actions, through Apple's
MetricKit.

**Marks.** The app marks each action while it runs with a MetricKit
signpost, under the category `actions`:

| Marks | When |
| --- | --- |
| `sync_catch_up`, `sync_wake`, `sync_renew`, `sync_push`, `sync_definitions`, `sync_pull_change` | Each sync step, while it holds the sync client's step lock (`platform-sync`, `SyncStep`) |
| `local_create`, `local_open`, `local_delete` | Creating, opening and deleting a local workspace |
| `lock`, `unlock` | Closing the local workspace's file as the phone locks, and allowing it again |
| `record_save`, `record_read`, `record_list`, `history`, `search`, `query`, `other_read`, `other_write` | Each request from the web view through the bridge, named by its method and the shape of its path |

A mark carries the action's name and nothing else: never a workspace, an
object, a record or a search term. The names are a fixed list
(`platform_device::marks::Action`). The Swift half can only signpost
names it lists, and a test checks that the two lists match. Each mark
reaches the platform on the action's own thread, as the action begins and
ends, through a direct call to the Swift half rather than the plugin's
queue: MetricKit measures what the app does between the two signposts, so
a mark that waited would measure the wrong interval. `os_signpost` is
quick and never blocks.

**Reports.** iOS delivers a report at most once a day. It covers the app's
processor and graphics time, time in the foreground and background,
storage writes, Wi-Fi and mobile data sent and received, and, for each
marked action, its count, processor time, writes, average memory and
average duration (the mean over every sample in MetricKit's duration
histogram). iOS 14 and later also deliver diagnostics: CPU and
disk-write exceptions, hangs and crashes. The app keeps each report for 30
days in its own container (Application Support, `energy/`, excluded from
iCloud and computer backups), at most 200 files. A day's metrics are kept
as a summary and the payload as iOS sent it, which adds the phone's model
and iOS version. Diagnostics are kept as counts only: their payloads can
carry exception messages and call stacks, so they are not stored.
`GET /api/device/energy` in the app shell answers the summaries. They are
the device's, not a member's: like the list of local workspaces, they
answer whoever uses the app. Reports arrive only on a real phone, and only from
the day after it starts measuring. In development, Xcode's **Debug →
Simulate MetricKit Payloads** delivers a sample.

**Minimum iOS versions.** Daily metrics and signposts need iOS 13, which
the system plugin's package already requires. Diagnostics need iOS 14 and
are guarded with `@available(iOS 14.0, *)`.

## Sharing with the workspace

A member can share their phone's daily summaries with the workspace's
server, so administrators can compare devices. The server half is built:

- The phone sends each day's summary to `PUT /devices/current/energy`
  with its own device token: the day's totals, each marked action's count,
  processor time, writes, memory and duration, and which app version, iOS
  version and phone model made them. Never a diagnostic's payload, a
  record, an object's or workspace's name, or a person: the device and its
  member come from the device's own row, not from what it sends.
- The server keeps them in `device_energy_days`, one row per device and
  day, under the workspace's row-level security. A day sent again replaces
  the one before. The worker deletes days after 90 days, and those of a
  device whose member left the workspace.
- Administrators read them at `GET /devices/energy` with
  `devices.energy.read`, which the administrator role has, a page at a
  time. Which device and member each day came from is shown only to those
  who may also manage devices (`devices.manage`).
- Turning sharing on and off is audited. Turning it off deletes everything
  the device sent (`DELETE /devices/current/energy`), and so does revoking
  the device. Sharing is the member's choice for their phone, so stopping
  it takes back what it gave.

Still to come: the switch in the app, off by default, and the sending,
and the administrators' page comparing devices per action and per day.

## Planned

- **The reports in the app.** A page in the app shows the summaries per
  day and per action, with an Export button for the member to share the
  payloads.
- **Opt-in sharing, in the app (#347).** The per-device switch, off by
  default, the sending, and the administrators' page (see above).

Both are on the roadmap under ADR 0024.

## Sources

- [Measuring your app's power use with Power Profiler](https://developer.apple.com/documentation/xcode/measuring-your-app-s-power-use-with-power-profiler)
- [Profile and optimize power usage in your app (WWDC25)](https://developer.apple.com/videos/play/wwdc2025/226)
- [Analyzing your app's battery use](https://developer.apple.com/documentation/xcode/analyzing-your-app-s-battery-use)
