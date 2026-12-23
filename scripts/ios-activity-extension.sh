#!/usr/bin/env bash
# Adds the app's widget extension (ADR 0054 §2: the activity in progress on
# the lock screen and in the Dynamic Island) to the iOS project
# `cargo tauri ios init` generated, and regenerates the Xcode project.
#
# Tauri's project.yml knows one target, the app. XcodeGen merges a spec
# named by `include:` under the spec that includes it, so the extension's
# target, and the app's dependency on it (which embeds it in the app's
# PlugIns folder), are written to gen/apple/activity.yml and project.yml
# gets one `include:` line. `cargo tauri ios build` does not regenerate the
# project, so the target stays. Running this twice changes nothing.
#
# The extension is two Swift files: activity-extension/ActivityWidget.swift
# and the attributes type the app's notices plugin also compiles
# (notices/ios/Sources/ProgressActivityAttributes.swift). Both are copied
# beside the generated project, so the type is written once.
#
# What it sets:
# - the bundle identifier `<the app's>.activity`, which Apple requires to
#   start with the app's own;
# - iOS 16.1 as the extension's minimum (Live Activities); the app's own
#   minimum is not raised, and an older iOS ignores the extension;
# - the app's two version numbers, which the App Store wants equal;
# - the signing team, when APPLE_DEVELOPMENT_TEAM is set or project.yml
#   has one. Signing is automatic. No entitlement, no App Group.
# - a build phase that signs the extension ad hoc when the build itself is
#   told not to sign (as Tauri builds with an App Store Connect key).
#   Tauri then signs the built app itself, and that signature would fail
#   over unsigned code inside the app. The export of the archive, run by
#   Xcode with the account's key, signs the app and the extension again
#   for distribution, each with its own profile.
#
# It also gives the app its privacy manifest, PrivacyInfo.xcprivacy
# (committed beside tauri.conf.json): the file is copied beside the
# generated project and named as a resource of the app's target, so it
# lands at the top of the built app. The extension has none: its code
# calls none of the APIs Apple asks a reason for.
#
# The target's name has no `_iOS` in it: Tauri finds the app's own build
# settings by that.
#
# XcodeGen also rewrites the project's `.entitlements` file from
# project.yml, where Tauri declares none; the file is kept as it was, as
# in ios-settings-bundle.sh.
#
# Run from apps/device-shell/src-tauri, after `cargo tauri ios init`.
set -Eeuo pipefail

target=ActivityExtension
spec=gen/apple/project.yml
[[ -f activity-extension/ActivityWidget.swift && -f notices/ios/Sources/ProgressActivityAttributes.swift && -f PrivacyInfo.xcprivacy && -f "$spec" ]] ||
  { echo "run from apps/device-shell/src-tauri after \`cargo tauri ios init\`" >&2; exit 1; }
command -v xcodegen >/dev/null || { echo "xcodegen is not installed" >&2; exit 1; }
command -v jq >/dev/null || { echo "jq is not installed" >&2; exit 1; }

folders=()
while IFS= read -r folder; do folders+=("$folder"); done < <(find gen/apple -mindepth 1 -maxdepth 1 -type d -name '*_iOS')
[[ ${#folders[@]} -eq 1 ]] ||
  { echo "the generated iOS project should have exactly one <app>_iOS folder, found ${#folders[@]}" >&2; exit 1; }
app_target=$(basename "${folders[0]}")
[[ "$app_target" =~ ^[A-Za-z0-9_-]+$ ]] ||
  { echo "unexpected app target name: $app_target" >&2; exit 1; }
grep -Eq "^  ${app_target}:\$" "$spec" ||
  { echo "$spec has no target $app_target" >&2; exit 1; }

identifier=$(jq -r .identifier tauri.conf.json)
[[ "$identifier" =~ ^[A-Za-z0-9.-]+$ ]] ||
  { echo "tauri.conf.json has no usable identifier" >&2; exit 1; }
app_plist="${folders[0]}/Info.plist"
short_version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app_plist")
build_version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$app_plist")
[[ "$short_version" =~ ^[0-9]+(\.[0-9]+){0,2}$ && "$build_version" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]] ||
  { echo "the app's Info.plist has no usable versions" >&2; exit 1; }
display_name=$(jq -r .productName tauri.conf.json)
[[ "$display_name" =~ ^[A-Za-z0-9\ ._-]+$ ]] ||
  { echo "tauri.conf.json has no usable productName" >&2; exit 1; }

# The team: the one the build is given, else the one Tauri wrote.
team="${APPLE_DEVELOPMENT_TEAM:-}"
if [[ -z "$team" ]]; then
  team=$(sed -n 's/^ *DEVELOPMENT_TEAM: *//p' "$spec" | head -n 1 | tr -d '"')
fi
[[ -z "$team" || "$team" =~ ^[A-Za-z0-9]+$ ]] ||
  { echo "the signing team is not a team identifier" >&2; exit 1; }

rm -rf "gen/apple/$target"
mkdir -p "gen/apple/$target"
cp activity-extension/ActivityWidget.swift notices/ios/Sources/ProgressActivityAttributes.swift "gen/apple/$target/"
# The privacy manifest, in a folder of its own: nothing else of the
# project's sources is there, so it is listed exactly once.
plutil -lint PrivacyInfo.xcprivacy >/dev/null
rm -rf gen/apple/Privacy
mkdir -p gen/apple/Privacy
cp PrivacyInfo.xcprivacy gen/apple/Privacy/PrivacyInfo.xcprivacy

{
  cat <<YAML
# Written by scripts/ios-activity-extension.sh; do not edit.
targets:
  $target:
    type: app-extension
    platform: iOS
    deploymentTarget: "16.1"
    sources:
      - path: $target
        excludes: ["Info.plist"]
    info:
      path: $target/Info.plist
      properties:
        CFBundleDisplayName: "$display_name"
        CFBundleShortVersionString: "$short_version"
        CFBundleVersion: "$build_version"
        NSExtension:
          NSExtensionPointIdentifier: com.apple.widgetkit-extension
    settings:
      base:
        PRODUCT_NAME: $target
        PRODUCT_BUNDLE_IDENTIFIER: $identifier.activity
        SWIFT_VERSION: "5.0"
        TARGETED_DEVICE_FAMILY: "1,2"
        CODE_SIGN_STYLE: Automatic
        GENERATE_INFOPLIST_FILE: false
        ENABLE_BITCODE: false
        SKIP_INSTALL: true
        APPLICATION_EXTENSION_API_ONLY: true
        ENABLE_USER_SCRIPT_SANDBOXING: false
        LD_RUNPATH_SEARCH_PATHS: "\$(inherited) @executable_path/Frameworks @executable_path/../../Frameworks"
        "EXCLUDED_ARCHS[sdk=iphoneos*]": x86_64
YAML
  # Quoted: an identifier such as 123456E789 is a number to YAML.
  [[ -z "$team" ]] || echo "        DEVELOPMENT_TEAM: \"$team\""
  cat <<YAML
    postBuildScripts:
      - name: Sign when the build does not
        basedOnDependencyAnalysis: false
        script: |
          if [ "\${CODE_SIGNING_ALLOWED:-YES}" = "NO" ] && [ "\${PLATFORM_NAME:-}" = "iphoneos" ]; then
            /usr/bin/codesign --force --sign - "\${CODESIGNING_FOLDER_PATH:?}"
          fi
  $app_target:
    sources:
      - path: Privacy/PrivacyInfo.xcprivacy
        buildPhase: resources
    dependencies:
      - target: $target
YAML
} >gen/apple/activity.yml

# One line in Tauri's spec, once.
if ! grep -Eq '^include:' "$spec"; then
  { printf 'include:\n  - activity.yml\n'; cat "$spec"; } >"$spec.new"
  mv "$spec.new" "$spec"
elif ! grep -Eq '^  - activity\.yml$' "$spec"; then
  echo "$spec already includes something else; add activity.yml to it by hand" >&2
  exit 1
fi

kept=$(mktemp -d)
trap 'rm -rf "$kept"' EXIT
entitlements=()
while IFS= read -r file; do entitlements+=("$file"); done < <(find gen/apple -maxdepth 2 -name '*.entitlements' -type f)
for ((i = 0; i < ${#entitlements[@]}; i++)); do cp "${entitlements[$i]}" "$kept/$i"; done
# As `cargo tauri ios init` runs it: the project lands beside the spec.
xcodegen generate --spec "$spec"
for ((i = 0; i < ${#entitlements[@]}; i++)); do
  cp "$kept/$i" "${entitlements[$i]}"
  cmp -s "$kept/$i" "${entitlements[$i]}" ||
    { echo "could not keep ${entitlements[$i]} across XcodeGen" >&2; exit 1; }
done

project=$(find gen/apple -mindepth 1 -maxdepth 1 -type d -name '*.xcodeproj' | head -n 1)
[[ -n "$project" ]] && grep -q "$target.appex" "$project/project.pbxproj" ||
  { echo "the Xcode project has no $target target after XcodeGen" >&2; exit 1; }
grep -q 'PrivacyInfo.xcprivacy in Resources' "$project/project.pbxproj" ||
  { echo "the Xcode project does not copy PrivacyInfo.xcprivacy into the app" >&2; exit 1; }
plutil -lint "gen/apple/$target/Info.plist" >/dev/null
[[ "$(/usr/libexec/PlistBuddy -c 'Print :NSExtension:NSExtensionPointIdentifier' "gen/apple/$target/Info.plist")" == com.apple.widgetkit-extension ]] ||
  { echo "the extension's Info.plist does not say it is a widget extension" >&2; exit 1; }
