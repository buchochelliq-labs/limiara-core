#!/usr/bin/env bash
# Puts the app's own icon into the iOS project that `cargo tauri ios init`
# generates. The generated project starts with Tauri's stock icon, so
# without this step the app on the phone shows Tauri's logo.
#
# Run from apps/device-shell/src-tauri after `cargo tauri ios init`. The
# source is icons/app-icon.png (1024 by 1024, drawn from icons/app-icon.svg).
# `cargo tauri icon` writes every iOS size into the generated AppIcon set and
# its desktop and Android sizes into a scratch folder, which is removed.
set -euo pipefail

[[ -f tauri.conf.json && -d gen/apple ]] ||
  { echo "run from apps/device-shell/src-tauri after \`cargo tauri ios init\`" >&2; exit 1; }
source_icon=icons/app-icon.png
icon_set=gen/apple/Assets.xcassets/AppIcon.appiconset
store_icon="$icon_set/AppIcon-512@2x.png"
[[ -f "$source_icon" ]] || { echo "$source_icon is missing" >&2; exit 1; }
[[ -d "$icon_set" ]] || { echo "the generated iOS project has no $icon_set" >&2; exit 1; }

# Removed first, so the check below fails if it is not written again and
# Tauri's stock icon would ship.
rm -f "$store_icon"
# The scratch folder must sit next to gen/: `cargo tauri icon` finds the
# iOS project from its output folder's parent.
scratch=icons-generated
rm -rf "$scratch"
trap 'rm -rf "$scratch"' EXIT
# The icon has no transparency; the colour is its background's, used where
# iOS needs an opaque icon.
cargo tauri icon "$source_icon" --output "$scratch" --ios-color '#0b0810'
[[ -s "$store_icon" ]] ||
  { echo "cargo tauri icon did not write $store_icon: Tauri's stock icon would ship" >&2; exit 1; }
echo "app icon: $(find "$icon_set" -name '*.png' | wc -l | tr -d ' ') sizes written to $icon_set"
