#!/usr/bin/env bash
# #386: the device crates and the app shell on iOS. macOS with Xcode only;
# CI runs it in the `ios` workflow.
#
# 1. Builds platform-objects, platform-sync and platform-device for iPhone
#    (aarch64-apple-ios) and for the Apple-silicon simulator.
# 2. Runs the object engine's conformance suite on SQLite and the
#    platform-device tests inside a booted iOS Simulator: the test binaries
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
# 6. Takes a photo through the shell and checks what was stored, then drives
#    the photo picker and the signature screen by the names VoiceOver reads
#    (ADR 0055, slice 3; apps/device-shell/ui-tests).
set -Eeuo pipefail
# SCRATCH: why the workspace is drawn blank in the simulator.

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


rustup target add aarch64-apple-ios-sim
app="$repository_root/scratch-app/Limiara.app"
if [[ ! -d "$app" ]]; then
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
built=$(find apps/device-shell/src-tauri/gen/apple/build -type d -name '*.app' -path '*sim*' | head -n 1)
[[ -n "$built" ]] || built=$(find apps/device-shell/src-tauri/gen/apple -type d -name '*.app' | head -n 1)
[[ -n "$built" ]] || { echo "the simulator app was not built" >&2; exit 1; }

mkdir -p scratch-app; ditto "$built" "$app"
fi
bash scripts/scratch-blank.sh "$app"
