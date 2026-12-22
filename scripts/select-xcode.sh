#!/usr/bin/env bash
# #452: build iOS with the newest installed Xcode whose major version is at
# least the one given (27 by default). From April 2027 App Store Connect
# refuses builds made with an SDK older than iOS 27 (warning 90725), and
# the simulator tests use the same Xcode so what is tested is what ships.
# Until that date, a runner image without it builds with its newest release
# Xcode and warns; from the date (the second argument, 2027-04-01 by
# default) it fails instead.
# macOS runners only: it switches Xcode with `sudo xcode-select`.
set -euo pipefail

minimum="${1:-27}"
required_from="${2:-2027-04-01}"
[[ "$minimum" =~ ^[0-9]+$ ]] || { echo "::error::minimum Xcode '$minimum' is not a number" >&2; exit 1; }
[[ "$required_from" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || { echo "::error::'$required_from' is not a date (YYYY-MM-DD)" >&2; exit 1; }
# Today's date, overridable for the script's own tests.
today="${SELECT_XCODE_TODAY:-$(date -u +%F)}"
xcodes="${SELECT_XCODE_APPLICATIONS:-/Applications}"

newer() { [[ -z "$1" ]] || [[ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -1)" == "$2" && "$1" != "$2" ]]; }

best="" best_version="" newest="" newest_version=""
for app in "$xcodes"/Xcode*.app; do
  [[ -d "$app" ]] || continue
  plist="$app/Contents/Info.plist"
  [[ -f "$plist" ]] || continue
  version=$("${SELECT_XCODE_PLISTBUDDY:-/usr/libexec/PlistBuddy}" -c 'Print :CFBundleShortVersionString' "$plist" 2>/dev/null || true)
  [[ "$version" =~ ^[0-9]+(\.[0-9]+)*$ ]] || continue
  echo "Installed: $app ($version)"
  # Betas and release candidates are not accepted by App Store Connect.
  [[ "$app" =~ [Bb]eta|_RC|Release_Candidate ]] && continue
  if newer "$newest_version" "$version"; then newest="$app" newest_version="$version"; fi
  ((${version%%.*} >= minimum)) || continue
  if newer "$best_version" "$version"; then best="$app" best_version="$version"; fi
done

if [[ -z "$best" ]]; then
  if [[ ! "$today" < "$required_from" ]]; then
    echo "::error::no Xcode $minimum or later is installed on this runner; App Store Connect requires the iOS $minimum SDK from $required_from (see #452)" >&2
    exit 1
  fi
  if [[ -z "$newest" ]]; then
    echo "::error::no release Xcode is installed on this runner" >&2
    exit 1
  fi
  echo "::warning::no Xcode $minimum or later on this runner image yet; building with $newest_version. App Store Connect requires the iOS $minimum SDK from $required_from (see #452)" >&2
  best="$newest" best_version="$newest_version"
fi

echo "Selected: $best ($best_version)"
if [[ -n "${SELECT_XCODE_DRY_RUN:-}" ]]; then exit 0; fi

sudo xcode-select -s "$best/Contents/Developer"
xcodebuild -version
xcodebuild -showsdks | grep -i iphoneos || true
