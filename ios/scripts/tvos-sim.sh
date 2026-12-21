#!/bin/bash
# Picks a tvOS simulator that this Xcode can run NyxframeTV's tests on and prints its id
# (stdout, one line). Creates one, downloading the tvOS platform first if the runner image
# has no usable runtime. Everything else (what it looked at and why) goes to stderr so a
# failed run says what the machine had.
#
#   ARCH_FLAGS: extra xcodebuild settings (optional). Run from ios/ after `xcodegen generate`.
#   (On an Intel Mac the simulators run x86_64 only: the project must not exclude it, or
#   xcodebuild lists no simulator at all, only the "Any tvOS Simulator Device" placeholder.)
set -uo pipefail

say() { echo "tvos-sim: $*" >&2; }
section() { echo "::group::tvos-sim: $*" >&2; }
endsection() { echo "::endgroup::" >&2; }
# shellcheck disable=SC2086
destinations() { xcodebuild -showdestinations -project ImageGallery.xcodeproj -scheme NyxframeTV $ARCH_FLAGS 2>&1; }
first_sim() { grep -oE 'platform:tvOS Simulator[^}]*id:[0-9A-F-]{36}' | head -1 | grep -oE '[0-9A-F-]{36}$'; }
ARCH_FLAGS="${ARCH_FLAGS:-}"

section "machine"
say "$(uname -m), macOS $(sw_vers -productVersion), $(xcodebuild -version | tr '\n' ' ')"
xcodebuild -showsdks 2>&1 | grep -i tv >&2
endsection

section "runtimes, device types and tvOS devices"
xcrun simctl list runtimes 2>&1 | grep -iE 'tvos|==' >&2
xcrun simctl list devicetypes 2>&1 | grep -i 'apple tv' >&2
xcrun simctl list devices tvOS 2>&1 >&2
endsection

OUT=$(destinations)
section "destinations"; echo "$OUT" >&2; endsection
SIM=$(echo "$OUT" | first_sim)

if [ -z "$SIM" ]; then
  say "no runnable tvOS simulator listed: downloading the tvOS platform"
  xcodebuild -downloadPlatform tvOS >&2 || say "downloadPlatform failed"
  RT=$(xcrun simctl list runtimes -j | python3 -c "import json,sys; r=[x for x in json.load(sys.stdin)['runtimes'] if x.get('platform')=='tvOS' and x.get('isAvailable')]; print(r[-1]['identifier'] if r else '')")
  say "newest available tvOS runtime: ${RT:-none}"
  xcrun simctl list runtimes -j 2>&1 | python3 -c "import json,sys; [print('tvos-sim: runtime', x['identifier'], x.get('version'), 'available' if x.get('isAvailable') else 'UNAVAILABLE', x.get('availabilityError',''), x.get('supportedArchitectures','')) for x in json.load(sys.stdin)['runtimes'] if x.get('platform')=='tvOS']" >&2
  if [ -n "$RT" ]; then
    SIM=$(xcrun simctl create "Apple TV 4K (3rd generation)" com.apple.CoreSimulator.SimDeviceType.Apple-TV-4K-3rd-generation-4K "$RT")
    say "created $SIM; booting it so CoreSimulator reports any problem now"
    xcrun simctl boot "$SIM" >&2 || say "boot failed"
    xcrun simctl bootstatus "$SIM" -b >&2 || say "bootstatus failed"
    OUT=$(destinations)
    section "destinations after creating $SIM"; echo "$OUT" >&2; endsection
    LISTED=$(echo "$OUT" | first_sim)
    [ -n "$LISTED" ] && SIM=$LISTED || say "xcodebuild still lists no tvOS simulator; using $SIM anyway"
  fi
fi

[ -n "$SIM" ] || { say "no tvOS simulator"; exit 1; }
say "using $SIM"
echo "$SIM"
