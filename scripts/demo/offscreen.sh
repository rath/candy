#!/bin/sh
# Render the real Candy editor and three gestures without displaying a window,
# taking a screenshot, or moving the user's pointer. Run scripts/build-app.sh first.
# Input is a 1640 × 1120 PNG. Coordinates in the JSON are source pixels:
# {"mosaic":[x,y,width,height],"highlight":[x1,y1,x2,y2],"pick":[x,y]}
# Use a Retina Mac for 100% zoom and native 2× toolbar artwork.
set -eu
if [ "$#" -ne 4 ]; then
    echo "Usage: $0 en|ko|ja IMAGE.png TARGETS.json OUTPUT_DIR" >&2
    exit 2
fi
case "$1" in
    en|ko|ja) ;;
    *) echo "Expected en, ko or ja" >&2; exit 2 ;;
esac
root=$(cd "$(dirname "$0")/../.." && pwd)
target=${CARGO_TARGET_DIR:-"$root/target"}
case "$target" in
    /*) ;;
    *) target="$root/$target" ;;
esac
resources="$root/dist/Candy.app/Contents/Resources"
if [ ! -f "$target/release/libcandy_ffi.a" ] || [ ! -d "$resources/$1.lproj" ]; then
    echo "Build the release app with scripts/build-app.sh first" >&2
    exit 1
fi

# Use a private, background-only app so Bundle.main resolves the same strings as
# the release bundle. Each invocation can run independently of the other languages.
mkdir -p "$root/.impeccable/review"
build=$(mktemp -d "$root/.impeccable/review/offscreen.XXXXXX")
trap 'rm -rf "$build"' EXIT
trap 'exit 1' HUP INT TERM
app="$build/CandyCapture.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" "$build/include"
cp -R "$resources"/*.lproj "$app/Resources/"
cat > "$app/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>me.told.candy.capture</string>
  <key>CFBundleExecutable</key><string>CandyCapture</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSBackgroundOnly</key><true/>
</dict></plist>
PLIST
cp "$root/macos/Sources/CCandy/include/candy.h" "$build/include/"
echo 'module CCandy { header "candy.h" export * }' > "$build/include/module.modulemap"
bin="$app/MacOS/CandyCapture"
swiftc -swift-version 6 -parse-as-library -module-name CandyKit -j 4 \
    -module-cache-path "$root/macos/.build/ModuleCache" -I "$build/include" \
    "$root"/macos/Sources/CandyKit/*.swift "$root/scripts/demo/offscreen.swift" \
    -L "$target/release" -lcandy_ffi -liconv -framework AppKit -framework Vision -framework ImageIO \
    -o "$bin"
"$bin" -AppleLanguages "($1)" -AppleLocale "$1" "$2" "$3" "$4"
