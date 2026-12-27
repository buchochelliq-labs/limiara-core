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
# XcodeGen also rewrites the project's `.entitlements` file from
# project.yml, where Tauri declares none: that would drop the entitlements
# the workflows copied in (`aps-environment`, so a TestFlight build has no
# push). The file is kept as it was before XcodeGen ran.
#
# A build that previews languages (LIMIARA_PREVIEW_LANGUAGES=1, ADR 0042
# §10) also takes the reasons for its permissions in them, from purposes/.
# No other build holds them: their translations are not reviewed.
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
for language in purposes/*.lproj; do
  rm -rf "$sources/$(basename "$language")"
  [[ "${LIMIARA_PREVIEW_LANGUAGES:-}" == 1 ]] || continue
  plutil -lint "$language/InfoPlist.strings" >/dev/null
  cp -R "$language" "$sources/"
done
kept=$(mktemp -d)
trap 'rm -rf "$kept"' EXIT
entitlements=()
while IFS= read -r file; do entitlements+=("$file"); done < <(find gen/apple -maxdepth 2 -name '*.entitlements' -type f)
for ((i = 0; i < ${#entitlements[@]}; i++)); do cp "${entitlements[$i]}" "$kept/$i"; done
# As `cargo tauri ios init` runs it: the project lands beside the spec.
xcodegen generate --spec gen/apple/project.yml
for ((i = 0; i < ${#entitlements[@]}; i++)); do
  cp "$kept/$i" "${entitlements[$i]}"
  cmp -s "$kept/$i" "${entitlements[$i]}" ||
    { echo "could not keep ${entitlements[$i]} across XcodeGen" >&2; exit 1; }
done
