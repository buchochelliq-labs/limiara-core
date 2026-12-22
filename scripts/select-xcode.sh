#!/usr/bin/env bash
# #452: build iOS with the newest installed Xcode whose major version is at
# least the one given (27 by default). From April 2027 App Store Connect
# refuses builds made with an SDK older than iOS 27 (warning 90725), and
# the simulator tests use the same Xcode so what is tested is what ships.
# macOS runners only: it switches Xcode with `sudo xcode-select`.
set -euo pipefail

minimum="${1:-27}"
[[ "$minimum" =~ ^[0-9]+$ ]] || { echo "::error::minimum Xcode '$minimum' is not a number" >&2; exit 1; }

best="" best_version=""
for app in /Applications/Xcode*.app; do
  [[ -d "$app" ]] || continue
  plist="$app/Contents/Info.plist"
  [[ -f "$plist" ]] || continue
  version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$plist" 2>/dev/null || true)
  [[ "$version" =~ ^[0-9]+(\.[0-9]+)*$ ]] || continue
  echo "Installed: $app ($version)"
  # Betas and release candidates are not accepted by App Store Connect.
  [[ "$app" =~ [Bb]eta|_RC|Release_Candidate ]] && continue
  ((${version%%.*} >= minimum)) || continue
  if [[ -z "$best_version" ]] || [[ "$(printf '%s\n%s\n' "$best_version" "$version" | sort -V | tail -1)" == "$version" ]]; then
    best="$app" best_version="$version"
  fi
done

if [[ -z "$best" ]]; then
  echo "::error::no Xcode $minimum or later is installed on this runner; App Store Connect requires the iOS $minimum SDK from April 2027 (see #452)" >&2
  exit 1
fi

sudo xcode-select -s "$best/Contents/Developer"
xcodebuild -version
xcodebuild -showsdks | grep -i iphoneos || true
