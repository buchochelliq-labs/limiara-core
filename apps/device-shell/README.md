# Device shell

The Limiara app for desktop, iOS and Android (ADR 0024 §5): the
same React shell as the browser (`apps/web`), packaged with Tauri 2 and
served from the `limiara://` scheme.

One scheme handler (`src-tauri/src/lib.rs`) answers the webview:

- `/api/...` goes to the local command bridge (`crates/platform-device`),
  which runs the server's own object routes over the encrypted replica on the
  device;
- everything else is the embedded web build, with `index.html` for the
  shell's client-side routes.

The shell and its API share one origin, so the web shell's relative
`/api/v1` requests need no changes, and nothing listens on a port. Every
response carries a strict content security policy: no third-party script
can run in the origin.

## Sign-in

The app opens signed out. The member enters the workspace address shown on
the web in Settings → Devices, and the app signs them in through their
default browser (ADR 0029 §7): the browser returns to
`http://127.0.0.1:47185/callback`, which the server must list in
`platform.devices.redirect_uris` (`LIMIARA_REDIRECT_URI` overrides it for
development). The first sync brings the workspace down, then the web shell
opens over it, with a bar for the sync state, the offline lease and
sign-out. Sign-out deletes the device's copy and its key.

The session and the database keys live in the platform keychain
(`src-tauri/src/keychain.rs`): the Keychain on macOS, the Credential Manager
on Windows, and the kernel keyring on Linux, which forgets them at logout.
The sign-in screen also opens a demonstration workspace with no server
(`src-tauri/src/fixture.rs`). It installs the Sales and Activities plugins
from their manifests and adds two workspace objects, Accounts and Contacts.
Its records cover:

- leads and opportunities on their paths and boards, with probability
  following the stage;
- tasks and events on the Activity timeline, with Log a call;
- many field types, tags, formulas and tracked history;
- related lists, quick actions and a validation rule.

Its dates are set from today, and it starts afresh at each launch.

`bash scripts/test-device-app-sign-in.sh` runs the same sign-in controller
headless against the API and the Keycloak fixture.

## Build and run

It is its own Cargo workspace because it links the platform's GUI libraries,
which the server workspace must not need. On Debian or Ubuntu:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libsoup-3.0-dev \
  libjavascriptcoregtk-4.1-dev libgtk-3-dev librsvg2-dev
pnpm --filter web build          # the shell embeds apps/web/dist
cd apps/device-shell/src-tauri
cargo run
```

`bash scripts/test-device-shell.sh` runs formatting, lints and the scheme
tests, then launches the app under Xvfb and checks that it stays up. CI runs
it in the `device-shell` job.

## iOS

The app is built from the library (`src/app.rs`, `tauri::mobile_entry_point`)
so Tauri can package it for iOS. On a Mac with Xcode and
`cargo install tauri-cli --version "^2.9" --locked`:

```sh
pnpm --filter web build
cd apps/device-shell/src-tauri
cargo tauri ios init     # generates gen/apple, which is not committed
cargo tauri ios dev      # or: cargo tauri ios build --debug --target aarch64-sim
```

`bash scripts/test-device-ios.sh` builds the device crates for iPhone and the
simulator, runs the object engine's conformance suite and the
`platform-device` tests inside an iOS Simulator, then packages, installs and
launches the app there. Last, the UI tests in `ui-tests/` drive the app's
screens by the names VoiceOver reads and look at what is drawn. The `ios` workflow runs it on a macOS runner
every night on `main`, and by hand on any branch.

The same job measures a local workspace (ADR 0024, "Standalone
workspaces"):
- A release build of `crates/platform-device/tests/local_footprint.rs`
  runs in the simulator. It defines an object with eleven fields and a
  validation rule, then saves 10,000 records one at a time through the
  bridge, on the encrypted database the app uses.
- It times opening a record, listing, filtering, search, a query and
  history, at 1,000 records and at 10,000.
- It also times edits, the recycle bin, and reopening the workspace, and
  breaks the disk use down by table.
- The script samples the process's memory and processor time from the
  Mac.
- `scripts/local-workspace-report.py` writes the results into the job
  summary, against our targets. The summary also explains what the
  simulator cannot show about a phone.
- The raw figures are uploaded as the `local-workspace-measurement`
  artifact.

Set `LIMIARA_FOOTPRINT_RECORDS` to measure another size. In the normal test
run the same test fills 300 records, so it keeps working.

Photos and signatures (ADR 0055) are in no released app yet. A development
build shows them when the web app is built with
`pnpm --filter web build:development` and the shell with
`--features development-file-fields`, which compiles in debug builds only.
`ui-tests/` drives them in the simulator, by the names VoiceOver reads
(`scripts/test-device-ios.sh`).

After `cargo tauri ios init`, `bash ../../../scripts/ios-settings-bundle.sh`
(from `apps/device-shell/src-tauri`) adds the app's page in the Settings app
(`Settings.bundle`) to the generated project and runs XcodeGen again,
keeping the project's entitlements file as it was (XcodeGen would otherwise
rewrite it without `aps-environment`); the `ios` and `testflight` workflows
do this and check the bundle is in the app.

`bash ../../../scripts/ios-app-icon.sh`, from the same folder, puts the app's
own icon (`icons/app-icon.png`) into the generated project in place of
Tauri's stock icon; the `testflight` workflow and
`scripts/test-device-ios.sh` run it after `cargo tauri ios init`.

### Local workspaces on iOS

ADR 0024, "Standalone workspaces" and "On the phone", has the design; on
iOS:
- The sign-in screen lists the phone's local workspaces, creates and opens
  them. The open one shows a bar with Close and "Delete this workspace…".
- Deleting asks for Face ID, Touch ID or the passcode every time, through
  the system's prompt (`NSFaceIDUsageDescription` is in `Info.ios.plist`).
  A phone without a passcode keeps its local workspaces and says why.
- The local directory has complete file protection. At start the shell
  sets it and, on a phone, reads it back; if that fails, local workspaces
  are unavailable rather than unprotected. The simulator does not enforce
  protection classes, so there the class is set but not checked. When the
  phone locks, the local files close and stay closed until it unlocks.
  Each workspace's folder of sealed files (ADR 0055) gets and checks the
  same class before its first file is written.
- Settings → Limiara: Server address (suggested on the sign-in screen),
  Sync on mobile data, Sync only while charging, Start in local workspace,
  Remind me to back up, Your name (for new local workspaces),
  About, and Diagnostics (local workspaces, last synced, storage used).
  These are preferences only, never secrets or security switches.
- To try it in the simulator: create a workspace, then lock the simulated
  phone (Device → Lock) and unlock it, and turn Sync on mobile data off in
  the Settings app. The simulator has no mobile data and reports no
  battery state, so the network and charging settings can only be tested
  on a phone.
- Backups: the open local workspace's Backups export an encrypted backup
  or its records as spreadsheets through the system's export sheet, after
  the owner check; "Restore from a backup" on the sign-in screen opens the
  system's file picker. The export is written to the app's temporary
  directory under complete protection and deleted once the sheet closes.
- Minimum versions: the app targets iOS 14, the `device-system` plugin
  iOS 13. The file picker's `UTType` initialiser is iOS 14, behind
  `#available`, with the iOS 13 picker otherwise; every other API it uses
  is older.

The `testflight` workflow builds the app in release mode, signs it for App
Store distribution and uploads it to TestFlight, on a manual run or an
`ios-v*` tag. Its secrets live in the `testflight` GitHub environment;
`docs/operations/testflight.md` is the runbook for setting them up, and
`scripts/check-ios-release-build.sh` checks that the release build carries
no debug-only code before it is uploaded.

## Android

With the Android SDK, the NDK (`NDK_HOME`), Java 17 and the Tauri CLI:

```sh
pnpm --filter web build
cd apps/device-shell/src-tauri
cargo tauri android init     # generates gen/android, which is not committed
cargo tauri android dev      # or: cargo tauri android build --debug --apk --target x86_64
```

On Android the keychain is the Android Keystore, through the
`device-keystore` plugin (`keystore/`): its Kotlin half keeps an AES-256-GCM
key in the Keystore and writes only ciphertext to the app's private
preferences. Debug builds store and read back a probe secret at launch, and
the emulator check confirms it reached the preferences only as ciphertext.

`bash scripts/test-device-android.sh build` builds the device crates for
arm64-v8a and x86_64, the x86_64 test binaries and a debug APK;
`bash scripts/test-device-android.sh device`, with an emulator attached, runs
the object engine's conformance suite and the `platform-device` tests on it,
then installs and launches the app and records its size and cold start. The
`android` workflow runs both on an Ubuntu runner every night on
`main`, and by hand on any branch.

## Phone sign-in

Phones sign in through the `device-browser` plugin (`browser/`):
`ASWebAuthenticationSession` on iOS and a Custom Tab on Android, redirecting
to `app.limiara.shell:/callback`, which the server must list in
`platform.devices.redirect_uris` (ADR 0029 §8). `src/phone.rs` maps the
plugin onto the controller's browser and redirect ports; its tests run on
the desktop. The emulator check confirms Android routes the redirect to the
plugin's redirect activity and that a stray redirect leaves the app running.

## Push

On iOS the `device-push` plugin (`push/`) registers for APNs and hands each
content-free push to the controller's wake, which completes the push for
iOS (ADR 0030 §5). `Info.ios.plist` declares the `remote-notification`
background mode, and `Entitlements.ios.plist` the `aps-environment`
entitlement, which Tauri's configuration cannot express: copy it over the
`.entitlements` file in `gen/apple` after `cargo tauri ios init`, as
`scripts/test-device-ios.sh` does. A real device token also needs a build
signed with the Apple team. The simulator delivers pushes only to an app
APNs has given a token, so the `ios` workflow has a debug simulator build
deliver a simulated push through the delegate's callback instead
(ADR 0030 §5). Android's FCM half is still to come.

## Route probe

The shell's local services (ADR 0034 §9) are reached only through
local-only capabilities that each native plugin declares and the
controller grants: `device.replica_changes` for the replica change feed and
`device.route_context` for the route the web shell shows. The web shell
sends its route, as a pattern name and ids, only because the bridge's UI
contributions carry `route_context: true`; the server's never do. See
[Device plugins](../../docs/plugins/device-plugins.md).

The `device-route-probe` plugin (`route-probe/`) is a debug-build test
plugin that declares `device.route_context` only and receives each route:
`src/probe.rs` follows the grant and hands every change to it. On desktop
it keeps what it received, and `tests/probe.rs` drives a route through the
`limiara://` scheme to it. On iOS and Android its Swift and Kotlin halves
write each route, as ids, to `device-route-probe.log` in the app's
temporary directory (the cache directory on Android). A CI runner cannot
tap through the web shell, so a debug build reports a record page of the
demonstration workspace through the scheme when `simulate-route` appears
there (`probe::simulate_if_asked`) and hands the outcome line to the native
half, which is the trail's only writer; the `ios` and `android` workflows
do that, wait for both the route and the outcome line, and check them.
