#!/usr/bin/env bash
# Adds the app's Settings bundle (apps/device-shell/src-tauri/Settings.bundle,
# ADR 0024 "Standalone workspaces") to the iOS project `cargo tauri ios init`
# generated, and regenerates the Xcode project from it.
#
# Tauri's project.yml takes the `<app>_iOS` folder as a source, and XcodeGen
# puts a `.bundle` found there in the app's resources, so the bundle is
# copied there and XcodeGen run again. `cargo tauri ios build` does not
# regenerate the project, so the bundle stays.
#
# Run from apps/device-shell/src-tauri, after `cargo tauri ios init`.
set -Eeuo pipefail

[[ -d Settings.bundle && -f gen/apple/project.yml ]] ||
  { echo "run from apps/device-shell/src-tauri after \`cargo tauri ios init\`" >&2; exit 1; }
command -v xcodegen >/dev/null || { echo "xcodegen is not installed" >&2; exit 1; }

folders=()
while IFS= read -r folder; do folders+=("$folder"); done < <(find gen/apple -mindepth 1 -maxdepth 1 -type d -name '*_iOS')
[[ ${#folders[@]} -eq 1 ]] ||
  { echo "the generated iOS project should have exactly one <app>_iOS folder, found ${#folders[@]}" >&2; exit 1; }
sources="${folders[0]}"
plutil -lint Settings.bundle/Root.plist >/dev/null
rm -rf "$sources/Settings.bundle"
cp -R Settings.bundle "$sources/Settings.bundle"
# As `cargo tauri ios init` runs it: the project lands beside the spec.
xcodegen generate --spec gen/apple/project.yml
