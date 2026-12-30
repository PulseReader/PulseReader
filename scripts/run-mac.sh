#!/bin/sh
set -e

here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
cargo build -p pulse_app
target=${CARGO_TARGET_DIR:-$(cargo metadata --no-deps --format-version 1 | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')}
program=$target/debug/PulseReader

icon=$here/assets/pulsereader.icns
app=$(dirname "$program")/bundle/PulseReader.app
inside=$app/Contents/MacOS/PulseReader

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$icon" "$app/Contents/Resources/PulseReader.icns"
cat >"$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>PulseReader</string>
    <key>CFBundleDisplayName</key>
    <string>PulseReader</string>
    <key>CFBundleIdentifier</key>
    <string>com.example.pulsereader</string>
    <key>CFBundleExecutable</key>
    <string>PulseReader</string>
    <key>CFBundleIconFile</key>
    <string>PulseReader</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST
cp "$program" "$inside.new"
mv -f "$inside.new" "$inside"
touch "$app"
register=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
if [ -x "$register" ]; then "$register" -f "$app" || true; fi

exec "$inside" "$@"
