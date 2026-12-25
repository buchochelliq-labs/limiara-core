#!/usr/bin/env bash
# SCRATCH: opens the workspace under several settings and takes pictures.
set -uo pipefail
app=$1; root=$PWD; out="$root/target/ios/scratch"; mkdir -p "$out"
id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")
sysctl -n hw.model machdep.cpu.brand_string; sw_vers; xcodebuild -version
xcrun simctl list runtimes; system_profiler SPDisplaysDataType | head -20
web="$root/target/ios/web"; mkdir -p "$web"
page() { printf '<!doctype html><meta name=viewport content="width=device-width"><body style="margin:0;font:30px sans-serif;background:#ffd"><h1>%s</h1><p>Words behind the bar</p><div style="position:fixed;inset:auto 0 0;height:200px;border-top:2px solid red;%s">bar</div>' "$1" "$2" >"$web/$1.html"; }
page plain "background:#cdfc"
page blur "background:#cdfc;-webkit-backdrop-filter:blur(18px);backdrop-filter:blur(18px)"
page both "background:#cdfc;-webkit-backdrop-filter:saturate(1.6) blur(18px);backdrop-filter:saturate(1.6) blur(18px)"
(cd "$web" && exec python3 -m http.server 8123 --bind 127.0.0.1) >/dev/null 2>&1 & server=$!
HELP='const all=()=>[...document.querySelectorAll("button,a,[role=button]")];const nap=ms=>new Promise(r=>setTimeout(r,ms));
const press=async(t)=>{for(let i=0;i<150;i++){const f=all().find(e=>((e.getAttribute("aria-label")||"")+"|"+e.textContent).replace(/[\u2066-\u2069]/g,"").split("|").some(x=>x.trim().startsWith(t)));if(f&&!f.disabled){f.click();return t+" pressed"}await nap(200)}return t+" NOT FOUND: "+all().map(e=>e.textContent.trim()).join("/").slice(0,600)};
const css=(t)=>{document.getElementById("scratch")?.remove();if(t){const s=document.createElement("style");s.id="scratch";s.textContent=t;document.head.append(s)}return "css "+t};'
NOBLUR='*,*::before,*::after{-webkit-backdrop-filter:none!important;backdrop-filter:none!important}'
asked=0
ask() { # file, text, where to keep the answer
  mv "$box/scratch.out" "$box/scratch.old" 2>/dev/null
  asked=$((asked + 1)); printf '%s' "$2" >"$box/asked"; mv "$box/asked" "$box/$1"
  for _ in $(seq 1 120); do
    if [[ -f "$box/scratch.out" ]]; then
      if [[ -n "${3:-}" ]]; then cp "$box/scratch.out" "$3"; else head -c 700 "$box/scratch.out"; echo; fi
      return
    fi
    sleep 0.5
  done
  echo "NO ANSWER to $1"
}
js() { ask scratch.js "$HELP $1"; }
shot() { xcrun simctl io "$sim" screenshot "$out/$name-$1.png" >/dev/null 2>&1; echo "PIC $name-$1 $(stat -f %z "$out/$name-$1.png" 2>/dev/null) bytes"; }
launch() { xcrun simctl terminate "$sim" "$id" >/dev/null 2>&1; xcrun simctl launch "$sim" "$id"; sleep 10; }
open() { js 'return await press("Open Photo check")'; sleep 8; }
ui() {
  xcodebuild test -project "$root/target/ios/DeviceShellUITests.xcodeproj" -scheme DeviceShellUITests -destination "id=$sim" \
    -derivedDataPath "$root/target/ios/ui-tests" -resultBundlePath "$out/$1.xcresult" CODE_SIGN_IDENTITY=- >"$out/$1.log" 2>&1
  echo "UI TEST $1 ended $?"; grep -E "error:|Tap |Press " "$out/$1.log" | cut -c1-200 | tail -25
}
device() { # name, type, runtime
  name=$1; echo "=== $name $2 $3 $(date +%T)"
  sim=$(xcrun simctl create "$1" "$2" "$3") || return 1
  xcrun simctl boot "$sim"; xcrun simctl bootstatus "$sim" -b >/dev/null
  xcrun simctl install "$sim" "$app"; launch
  box="$(xcrun simctl get_app_container "$sim" "$id" data)/tmp"
  touch "$box/simulate-photo"
  for _ in $(seq 1 90); do grep -q "simulated" "$box/device-route-probe.log" 2>/dev/null && break; sleep 1; done
  tail -n 1 "$box/device-route-probe.log"
  launch; shot 01-signin; open; shot 02-open; sleep 10; shot 03-open-later
  js 'const b=document.querySelector(".tab-bar");return JSON.stringify({at:location.href,w:innerWidth,h:innerHeight,bar:b&&getComputedStyle(b).webkitBackdropFilter,top:document.elementFromPoint(innerWidth/2,innerHeight/2)?.outerHTML.slice(0,200),n:document.querySelectorAll("*").length,vis:document.visibilityState})'
}
full() {
  ask scratch.cmd tree "$out/$name-tree.txt"
  ask scratch.cmd snapshot; cp "$box/scratch.png" "$out/$name-04-page-itself.png" 2>/dev/null
  xcrun simctl spawn "$sim" log show --last 2m --style compact --predicate 'messageType == error OR messageType == fault' >"$out/$name-errors.log" 2>&1
  js "return css('$NOBLUR')"; sleep 3; shot 05-noblur
  js "return css('')"; sleep 3; shot 06-blur-again
  js "return css('.tab-bar{display:none!important}')"; sleep 3; shot 07-no-tab-bar
  js "return css('.tab-bar{-webkit-backdrop-filter:blur(18px)!important;backdrop-filter:blur(18px)!important}')"; sleep 3; shot 08-blur-only
  js "return css('')"; ask scratch.cmd opaque; sleep 3; shot 09-opaque
  js "return css('$NOBLUR .shell{display:none!important} body{background:orange!important}')"; sleep 3; shot 10-orange
  js "return css('')"
}
picker() {
  js 'const a=await press("Open navigation");await nap(800);const b=await press("All features");await nap(1500);const c=await press("Samples");await nap(1500);const d=await press("First sample");await nap(2500);return [a,b,c,d].join(", ")'
  sleep 2; shot "$1-record"; js 'return await press("Choose photos")'; sleep 8; shot "$1-picker"
}
settings() {
  launch; js "return css('$NOBLUR')"; open; shot 20-never-blurred; picker 21-never-blurred
  export SIMCTL_CHILD_SCRATCH_NO_APPEARANCE=1; launch; open; shot 30-no-appearance; picker 31-no-appearance; unset SIMCTL_CHILD_SCRATCH_NO_APPEARANCE
  xcrun simctl spawn "$sim" defaults write com.apple.Accessibility EnhancedBackgroundContrastEnabled -bool true
  xcrun simctl spawn "$sim" notifyutil -p com.apple.accessibility.cache.enhance.background.contrast
  launch; open; shot 40-reduce-transparency; picker 41-reduce-transparency
  xcrun simctl spawn "$sim" defaults write com.apple.Accessibility EnhancedBackgroundContrastEnabled -bool false
}
safari() { for p in plain blur both; do xcrun simctl openurl "$sim" "http://127.0.0.1:8123/$p.html"; sleep 12; shot "50-safari-$p"; done; xcrun simctl terminate "$sim" com.apple.mobilesafari; }
runtimes=$(xcrun simctl list runtimes --json | jq '[.runtimes[]|select(.isAvailable and .platform=="iOS")]|sort_by(.version|split(".")|map(tonumber))')
newest=$(jq -r 'last|.identifier' <<<"$runtimes"); oldest=$(jq -r 'first|.identifier' <<<"$runtimes")
now=$(jq -r 'last|[.supportedDeviceTypes[]|select(.productFamily=="iPhone")]|last|.identifier' <<<"$runtimes")
new=com.apple.CoreSimulator.SimDeviceType.iPhone-17
xcodegen generate --spec apps/device-shell/ui-tests/project.yml --project "$root/target/ios"

windows() { echo "WINDOWS $name $1"; ask scratch.cmd windows; }
typed() { launch; shot "$1-0-signin"; windows "$1 at sign-in"; ask scratch.cmd typing; sleep 2; windows "$1 after typing"; shot "$1-1-typed"; open; windows "$1 workspace open"; shot "$1-2-open"; }
if device now "$now" "$newest"; then
  touch "$box/scratch-old"
  launch; windows "old, no typing, at sign-in"; open; windows "old, no typing"; shot 60-old-untyped
  typed 61-old
  picker 61-old
  ask scratch.cmd dismiss; sleep 2; ask scratch.cmd unpaint; sleep 2; shot 61-old-3-unpainted
  xcrun simctl terminate "$sim" "$id"
  ui now-old & running=$!
  for _ in $(seq 1 200); do grep -q "Tap Application" "$out/now-old.log" 2>/dev/null && break; sleep 1; done
  sleep 12; windows "old, under the UI test"; shot 62-old-ui
  ask scratch.cmd unpaint; sleep 2; shot 62-old-ui-unpainted
  wait "$running"
  mv "$box/scratch-old" "$box/scratch-off"
  typed 63-fixed; picker 63-fixed
  ui now-fixed
fi
xcrun simctl shutdown "$sim"
if device old "$new" "$oldest"; then typed 63-fixed; ui old-fixed; fi
xcrun simctl shutdown "$sim"
kill "$server"
echo "=== done $(date +%T), $asked questions"
exit 0
