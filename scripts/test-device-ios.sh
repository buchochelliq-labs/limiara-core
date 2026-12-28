#!/usr/bin/env bash
# #386: the device crates and the app shell on iOS. macOS with Xcode only;
# CI runs it in the `ios` workflow.
#
# 1. Builds platform-objects, platform-sync and platform-device for iPhone
#    (aarch64-apple-ios) and for the Apple-silicon simulator.
# 2. Runs the object engine's conformance suite on SQLite, the carried
#    plugins' tests and the platform-device tests inside a booted iOS Simulator: the test binaries
#    are built for the simulator and started there with `simctl spawn`.
# 3. Measures a local workspace (ADR 0024, "Standalone workspaces") in a
#    release build on the simulator: 10,000 records saved and read through
#    the bridge, with disk, memory and processor time, in the job summary
#    (`scripts/local-workspace-report.py`), and an estimate of the battery
#    each action uses on a phone (`scripts/local-workspace-energy.py`).
# 4. Packages the Tauri shell as a simulator app (`cargo tauri ios build`)
#    with its Settings bundle and Face ID usage description, installs and
#    launches it, and records its size and cold start in the
#    job summary against ADR 0024's footprint budget.
# 5. Delivers a simulated push through the controller's wake (ADR 0030 §5),
#    and a simulated route through the route probe (ADR 0034 §9): the web
#    shell's route message reaches the probe's Swift half.
# 6. Takes a photo through the shell and checks what was stored (ADR 0055,
#    slice 3).
# 7. Drives the screens by the names VoiceOver reads
#    (apps/device-shell/ui-tests): changes light and dark in Settings and
#    looks at the screen after each change, then chooses a photo in the
#    phone's picker and signs.
set -Eeuo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repository_root"

[[ "$(uname -s)" == Darwin ]] || { echo "iOS builds need macOS with Xcode" >&2; exit 1; }

summary="${GITHUB_STEP_SUMMARY:-/dev/stdout}"
work_root="$repository_root/target/ios"
mkdir -p "$work_root/tmp"
simulator=""
sampling=""

log() { printf '== %s\n' "$*"; }
cleanup() {
  status=$?
  [[ -n "$sampling" ]] && { kill "$sampling" 2>/dev/null || true; }
  [[ -n "$simulator" ]] && { xcrun simctl shutdown "$simulator" >/dev/null 2>&1 || true; xcrun simctl delete "$simulator" >/dev/null 2>&1 || true; }
  exit "$status"
}
trap cleanup EXIT

crates=(-p platform-objects -p platform-sync -p platform-device)
rustup target add aarch64-apple-ios aarch64-apple-ios-sim

log "building the device crates for iPhone and the simulator"
cargo build --locked --target aarch64-apple-ios "${crates[@]}"
cargo build --locked --target aarch64-apple-ios-sim "${crates[@]}"

log "booting a simulator"
# The newest available iOS runtime, and an iPhone that runtime supports: the
# newest device type overall can be one the runtime cannot run.
runtime_json=$(xcrun simctl list runtimes --json |
  jq '[.runtimes[] | select(.isAvailable and .platform == "iOS")] | sort_by(.version | split(".") | map(tonumber)) | last')
runtime=$(jq -r '.identifier' <<<"$runtime_json")
device_type=$(jq -r '[.supportedDeviceTypes[]? | select(.productFamily == "iPhone")] | last | .identifier' <<<"$runtime_json")
device_name="$(jq -r '[.supportedDeviceTypes[]? | select(.productFamily == "iPhone")] | last | .name' <<<"$runtime_json") ($(jq -r '.name' <<<"$runtime_json"))"
[[ -n "$runtime" && "$runtime" != null && -n "$device_type" && "$device_type" != null ]] ||
  { echo "no iOS simulator runtime is installed" >&2; exit 1; }
simulator=$(xcrun simctl create "limiara-ci-$$" "$device_type" "$runtime")
xcrun simctl boot "$simulator"
xcrun simctl bootstatus "$simulator" -b >/dev/null

log "running the conformance suite and the platform-device tests on the simulator"
# Built in two invocations: `--test` filters the targets of every package
# on the command line, so it would drop platform-device's own tests.
test_binaries() {
  cargo test --locked --no-run --target aarch64-apple-ios-sim --message-format=json "$@" |
    jq -r 'select(.reason == "compiler-artifact" and .profile.test == true and .executable != null) | .executable'
}
# The engine's suite and the carried plugins' are built side by side: apart, the second waits for the first.
conformance=$(test_binaries -p platform-objects -p carried-plugin-tests --test store_sqlite)
device=$(test_binaries -p platform-device)
[[ $(grep -c . <<<"$conformance") -eq 2 ]] || { echo "the conformance suite and the carried plugins' tests were not both built" >&2; exit 1; }
grep -q '/bridge-' <<<"$device" || { echo "the platform-device bridge tests were not built" >&2; exit 1; }
tests=$(printf '%s\n%s\n' "$conformance" "$device")
while IFS= read -r binary; do
  log "simulator: $(basename "$binary")"
  # The simulator shares the Mac's file system, so a host directory serves
  # as the tests' temporary directory.
  SIMCTL_CHILD_TMPDIR="$work_root/tmp" xcrun simctl spawn "$simulator" "$binary"
done <<<"$tests"

log "measuring a local workspace on the simulator"
# A release build, as the app ships, filling a local workspace through the
# bridge the web view calls. Its memory and processor time are sampled
# from the Mac: a simulator process is one of the Mac's own processes.
footprint=$(cargo test --locked --release --no-run --target aarch64-apple-ios-sim --message-format=json \
    -p platform-device --test local_footprint |
  jq -r 'select(.reason == "compiler-artifact" and .profile.test == true and .executable != null) | .executable')
[[ -n "$footprint" ]] || { echo "the local workspace measurement was not built" >&2; exit 1; }
footprint_report="$work_root/local-workspace.json"
footprint_pid="$work_root/local-workspace.pid"
footprint_samples="$work_root/local-workspace-samples.txt"
footprint_log="$work_root/local-workspace.log"
footprint_marks="$work_root/local-workspace-marks.txt"
footprint_rusage="$work_root/local-workspace-rusage.jsonl"
footprint_energy="$work_root/local-workspace-energy.json"
rm -f "$footprint_report" "$footprint_pid" "$footprint_samples" "$footprint_marks" "$footprint_rusage" "$footprint_energy"
# Processor time, wake-ups and writes every 50 ms, for the battery estimate.
python3 scripts/rusage-sampler.py "$footprint_pid" "$footprint_rusage" 0.05 &
sampling=$!
SIMCTL_CHILD_TMPDIR="$work_root/tmp" \
  SIMCTL_CHILD_LIMIARA_FOOTPRINT_RECORDS="${LIMIARA_FOOTPRINT_RECORDS:-10000}" \
  SIMCTL_CHILD_LIMIARA_FOOTPRINT_REPORT="$footprint_report" \
  SIMCTL_CHILD_LIMIARA_FOOTPRINT_PID="$footprint_pid" \
  SIMCTL_CHILD_LIMIARA_FOOTPRINT_MARKS="$footprint_marks" \
  SIMCTL_CHILD_LIMIARA_FOOTPRINT_IDLE_SECONDS="${LIMIARA_FOOTPRINT_IDLE_SECONDS:-30}" \
  xcrun simctl spawn "$simulator" "$footprint" --exact \
    a_local_workspace_on_a_device_costs_what_the_report_says >"$footprint_log" 2>&1 &
measuring=$!
while kill -0 "$measuring" 2>/dev/null; do
  if [[ -s "$footprint_pid" ]]; then
    ps -o rss=,time= -p "$(cat "$footprint_pid")" >>"$footprint_samples" 2>/dev/null || true
  fi
  sleep 0.5
done
if ! wait "$measuring"; then
  kill "$sampling" 2>/dev/null || true
  tail -n 60 "$footprint_log"
  echo "the local workspace measurement failed" >&2
  exit 1
fi
[[ -s "$footprint_report" ]] || { echo "the local workspace measurement wrote no report" >&2; exit 1; }
host_processor="$(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores"
python3 scripts/local-workspace-report.py "$footprint_report" "$footprint_samples" \
  "$device_name" "$host_processor" >>"$summary"
# The sampler stops once the process has ended.
wait "$sampling" || true
python3 scripts/local-workspace-energy.py "$footprint_marks" "$footprint_rusage" \
  scripts/battery-model.json "$footprint_energy" >>"$summary"

log "packaging the app shell for the simulator"
# The build that shows photos and signatures (ADR 0055): never a release.
pnpm --filter web build:development
(
  cd apps/device-shell/src-tauri
  [[ -d gen/apple ]] || cargo tauri ios init --ci
  # Tauri's configuration has no iOS entitlements, so the committed file
  # replaces the generated project's own.
  entitlements=$(find gen/apple -maxdepth 2 -name '*.entitlements' | head -n 1)
  [[ -n "$entitlements" ]] || { echo "the generated iOS project has no entitlements file" >&2; exit 1; }
  cp Entitlements.ios.plist "$entitlements"
  bash ../../../scripts/ios-app-icon.sh
  # With the permission reasons in the languages a build can preview.
  LIMIARA_PREVIEW_LANGUAGES=1 bash ../../../scripts/ios-settings-bundle.sh
  # The widget extension that draws the activity in progress (ADR 0054):
  # this build is the first place its Swift is compiled.
  bash ../../../scripts/ios-activity-extension.sh
  cargo tauri ios build --ci --debug --target aarch64-sim --features development-file-fields
)
app=$(find apps/device-shell/src-tauri/gen/apple/build -type d -name '*.app' -path '*sim*' | head -n 1)
[[ -n "$app" ]] || app=$(find apps/device-shell/src-tauri/gen/apple -type d -name '*.app' | head -n 1)
[[ -n "$app" ]] || { echo "the simulator app was not built" >&2; exit 1; }
bundle_id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")
# The Settings app shows the app's page from this bundle.
plutil -lint "$app/Settings.bundle/Root.plist" >/dev/null ||
  { echo "the app has no Settings bundle" >&2; exit 1; }
/usr/libexec/PlistBuddy -c 'Print :NSFaceIDUsageDescription' "$app/Info.plist" >/dev/null ||
  { echo "the app's Info.plist has no Face ID usage description" >&2; exit 1; }
# The camera's reason is the committed one, and in Portuguese as well.
[[ "$(/usr/libexec/PlistBuddy -c 'Print :NSCameraUsageDescription' "$app/Info.plist")" == "$(/usr/libexec/PlistBuddy -c 'Print :NSCameraUsageDescription' apps/device-shell/src-tauri/Info.ios.plist)" ]] ||
  { echo "the app's Info.plist does not have the committed camera usage description" >&2; exit 1; }
for language in en pt-PT; do
  plutil -extract NSCameraUsageDescription raw "$app/$language.lproj/InfoPlist.strings" >/dev/null ||
    { echo "the app has no camera usage description in $language" >&2; exit 1; }
done
# The privacy manifest: the committed file, at the top of the app.
# Compared as XML: Xcode may rewrite a property list as binary when it
# copies it into the app.
[[ -f "$app/PrivacyInfo.xcprivacy" ]] ||
  { echo "the app has no PrivacyInfo.xcprivacy" >&2; exit 1; }
plutil -lint "$app/PrivacyInfo.xcprivacy" >/dev/null
[[ "$(plutil -convert xml1 -o - "$app/PrivacyInfo.xcprivacy")" == "$(plutil -convert xml1 -o - apps/device-shell/src-tauri/PrivacyInfo.xcprivacy)" ]] ||
  { echo "the app's PrivacyInfo.xcprivacy is not the committed one" >&2; exit 1; }
# Told, not asserted: which of the C calls Apple asks a reason for the
# app's executable names, so the manifest can be kept true to the binary.
# A simulator build links what a device build links.
executable="$app/$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Info.plist")"
named=$(nm -u "$executable" 2>/dev/null |
  grep -Eo '_(mach_absolute_time|statfs|statvfs|fstatfs|fstatvfs|stat|fstat|lstat|fstatat|getattrlist|getattrlistbulk|fgetattrlist|getattrlistat)(\$[A-Z0-9]+)?$' |
  sort -u | tr '\n' ' ' || true)
echo "required-reason C calls the executable names: ${named:-none}"
# The activity in progress (ADR 0054): the app says it has Live Activities,
# and carries the widget extension that draws them, named after the app.
[[ "$(/usr/libexec/PlistBuddy -c 'Print :NSSupportsLiveActivities' "$app/Info.plist" 2>/dev/null)" == true ]] ||
  { echo "the app's Info.plist does not declare Live Activities" >&2; exit 1; }
extension="$app/PlugIns/ActivityExtension.appex"
[[ -d "$extension" && -f "$extension/ActivityExtension" ]] ||
  { echo "the app has no widget extension in PlugIns" >&2; exit 1; }
[[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$extension/Info.plist")" == "$bundle_id.activity" ]] ||
  { echo "the widget extension's identifier is not $bundle_id.activity" >&2; exit 1; }
[[ "$(/usr/libexec/PlistBuddy -c 'Print :NSExtension:NSExtensionPointIdentifier' "$extension/Info.plist")" == com.apple.widgetkit-extension ]] ||
  { echo "the app's extension is not a widget extension" >&2; exit 1; }
[[ "$(/usr/libexec/PlistBuddy -c 'Print :MinimumOSVersion' "$extension/Info.plist")" == 16.1 ]] ||
  { echo "the widget extension's minimum iOS is not 16.1" >&2; exit 1; }

log "installing and launching $(basename "$app")"
xcrun simctl install "$simulator" "$app"
# Cold start: `simctl launch` returns once the app's process has started.
started=$(python3 -c 'import time; print(time.time())')
xcrun simctl launch "$simulator" "$bundle_id" >/dev/null
launched=$(python3 -c 'import time; print(time.time())')
sleep 10
# Captured before searching: `grep -q` stops reading at its first match,
# and launchctl, killed by the broken pipe, would fail the pipeline.
services=$(xcrun simctl spawn "$simulator" launchctl list)
grep -q "$bundle_id" <<<"$services" ||
  { echo "the app exited within 10 seconds of launch" >&2; exit 1; }

log "delivering a simulated push"
# The app declares background pushes (Info.ios.plist), and a content-free
# push reaches the controller's wake, whose outcome completes it for iOS
# (ADR 0030 §5). Signed out, the wake has no workspace to sync.
/usr/libexec/PlistBuddy -c 'Print :UIBackgroundModes' "$app/Info.plist" | grep -q remote-notification ||
  { echo "the app does not declare remote-notification background mode" >&2; exit 1; }
# The plugin keeps a trail of each step in the app's temporary directory;
# the simulator's containers sit on the Mac's own file system.
container=$(xcrun simctl get_app_container "$simulator" "$bundle_id" data)
trail="$container/tmp/device-push.log"
# The simulator hands a push to an app only once APNs has given it a
# token, which a CI runner never gets, so `simctl push` cannot reach it.
# A debug simulator build delivers a push through the delegate's callback
# when this file appears (the plugin's `watchForSimulatedPushes`).
touch "$container/tmp/simulate-push"
push_log=""
# The plugin records the result it handed iOS: 1 is `.noData`.
done_line="iOS told: 1"
for _ in $(seq 1 30); do
  sleep 1
  push_log=$(cat "$trail" 2>/dev/null || true)
  grep -q "$done_line" <<<"$push_log" && break
done
echo "--- the push plugin's trail"
printf '%s\n' "${push_log:-(none: the plugin never started)}"
if ! grep -q "$done_line" <<<"$push_log"; then
  executable=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Info.plist")
  echo "--- the app's own log"
  xcrun simctl spawn "$simulator" log show --last 10m --style compact \
    --predicate "process == \"$executable\"" 2>/dev/null | tail -n 60 || true
  grep -q "delivering a simulated push" <<<"$push_log" ||
    { echo "the debug build did not pick up the simulated push" >&2; exit 1; }
  grep -q "woken by a push" <<<"$push_log" || { echo "the push did not reach the plugin" >&2; exit 1; }
  echo "the push did not complete through the controller's wake" >&2
  exit 1
fi
services=$(xcrun simctl spawn "$simulator" launchctl list)
grep -q "$bundle_id" <<<"$services" || { echo "the app exited after the push" >&2; exit 1; }

# Pictures in the app's own files, of every kind that is taken. iOS keeps its
# pictures of the app's screens in Library/SplashBoard.
pictures() {
  find "$container" -path "$container/Library/SplashBoard" -prune -o -type f \( -iname '*.jpg' \
    -o -iname '*.jpeg' -o -iname '*.heic' -o -iname '*.heif' -o -iname '*.png' -o -iname '*.webp' \) -print
}
no_pictures() {
  local found
  found=$(pictures)
  [[ -z "$found" ]] || { printf '%s:\n%s\n' "$1" "$found" >&2; exit 1; }
}

log "taking a photo through the shell"
# A debug build makes a local workspace with a photo field when this file
# appears, and takes a photo into it as the page would. The simulator has no
# camera, so the plugin makes a picture up: 4032 by 3024 turned on its side,
# with a place, a camera and a comment in it. The probe checks what was
# stored and says its sizes.
photo_trail="$container/tmp/device-route-probe.log"
touch "$container/tmp/simulate-photo"
photo_log=""
for _ in $(seq 1 90); do
  sleep 1
  photo_log=$(cat "$photo_trail" 2>/dev/null || true)
  grep -Eq "simulated a photo:|the simulated photo failed" <<<"$photo_log" && break
done
photo_line=$(grep -E "simulated a photo:|the simulated photo failed" <<<"$photo_log" | tail -n 1 || true)
echo "${photo_line:-(none: the photo was not taken)}"
grep -Eq "simulated a photo: [0-9]+ by [0-9]+ in [0-9]+ bytes, preview [0-9]+ bytes, no metadata" <<<"$photo_line" ||
  { echo "the photo was not taken, reduced and cleaned" >&2; exit 1; }
echo "Photo in the simulator (a made-up picture, not a real one): ${photo_line#*simulated a photo: }." >>"$summary"
no_pictures "a photo was left on the disk as an ordinary file"

log "launching after a chosen photo was left behind"
# As when iOS ends the app between the picker's writing its copy, the
# original with its place, and the plugin's reading it. The launch deletes
# it, and nothing else that is there.
xcrun simctl terminate "$simulator" "$bundle_id"
left_folders=(device-photos .com.apple.Foundation.NSItemProvider.left TemporaryItems/.com.apple.Foundation.NSItemProvider.left)
for folder in "${left_folders[@]}"; do
  mkdir -p "$container/tmp/$folder"
  echo "a photo" >"$container/tmp/$folder/left.heic"
done
echo "not a photo" >"$container/tmp/left-alone"
xcrun simctl launch "$simulator" "$bundle_id" >/dev/null
for _ in $(seq 1 30); do
  sleep 1
  [[ -n "$(pictures)" ]] || break
done
no_pictures "a launch kept a chosen photo that was left behind"
[[ -f "$container/tmp/left-alone" ]] || { echo "the launch deleted a file that is not a photo's" >&2; exit 1; }

log "delivering a simulated route"
# The route probe (route-probe/, ADR 0034 §9) is a debug-build test plugin
# that declares `device.route_context`. A debug build reports a record
# page of the demonstration workspace through the limiara:// scheme, as
# the web shell does when it navigates, when this file appears; the
# probe's Swift half records the route it received, as ids, and the shell's
# outcome line, in whichever order they arrive: wait for both.
route_trail="$container/tmp/device-route-probe.log"
touch "$container/tmp/simulate-route"
route_log=""
for _ in $(seq 1 30); do
  sleep 1
  route_log=$(cat "$route_trail" 2>/dev/null || true)
  grep -q "the simulated route failed" <<<"$route_log" && break
  grep -q '^route: record ' <<<"$route_log" && grep -q "simulated a route to" <<<"$route_log" && break
done
echo "--- the route probe's trail"
printf '%s\n' "${route_log:-(none: the probe never started)}"
grep -q "listening for routes" <<<"$route_log" || { echo "the route probe's Swift half did not start" >&2; exit 1; }
grep -q "simulated a route to" <<<"$route_log" || { echo "the simulated route did not go through the shell" >&2; exit 1; }
grep -Eq '^route: record [a-z0-9_.]+:[a-z0-9_]+ [0-9a-z]{18}$' <<<"$route_log" ||
  { echo "the route did not reach the probe's Swift half as ids" >&2; exit 1; }
services=$(xcrun simctl spawn "$simulator" launchctl list)
grep -q "$bundle_id" <<<"$services" || { echo "the app exited after the route" >&2; exit 1; }

log "driving the screens, by the names VoiceOver reads"
# UI tests in a project of their own: they start the installed app by its
# identifier, so the generated project is left alone.
xcodegen generate --spec apps/device-shell/ui-tests/project.yml --project "$work_root"
rm -rf "${work_root:?}/ui-tests.xcresult"
xcodebuild test -project "$work_root/DeviceShellUITests.xcodeproj" -scheme DeviceShellUITests \
  -destination "id=$simulator" -derivedDataPath "$work_root/ui-tests" \
  -resultBundlePath "$work_root/ui-tests.xcresult" CODE_SIGN_IDENTITY=- ||
  { echo "the screens failed their checks; the result bundle has pictures of them" >&2; exit 1; }
no_pictures "a chosen photo was left on the disk"
picked_in=$(cat "$container/tmp/device-photos.log" 2>/dev/null || true)
echo "the picker's copy was in: ${picked_in#*"$container"/}"
grep -Eq '/tmp/(TemporaryItems/)?\.com\.apple\.Foundation\.NSItemProvider\.[^/]+$' <<<"$picked_in" ||
  { echo "the picker's copy is not where the app looks for one left behind (src/photos.rs)" >&2; exit 1; }

app_size=$(du -sk "$app" | awk '{print $1}')
binary_size=$(du -k "$app/$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Info.plist")" | awk '{print $1}')
{
  echo "### iOS footprint (debug simulator build)"
  echo
  echo "| Measure | Value |"
  echo "| --- | --- |"
  echo "| App bundle | $((app_size / 1024)) MiB |"
  echo "| Executable | $((binary_size / 1024)) MiB |"
  echo "| Cold launch (\`simctl launch\`) | $(python3 -c "print(f'{$launched - $started:.1f} s')") |"
  echo
  echo "ADR 0024's budget is for release device builds; a debug simulator build is an upper bound."
} >>"$summary"
log "iOS build, simulator tests, app launch, simulated push and route, and the screens passed"
