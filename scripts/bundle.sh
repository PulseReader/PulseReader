set -eu

program=${1:?Name the program to put in the app.}
app=${2:?Name the app to make.}
version=${3:?Name the version, such as 0.1.0.}
here=$(cd "$(dirname "$0")/.." && pwd)
inside=$app/Contents/MacOS/PulseReader

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$here/assets/pulsereader.icns" "$app/Contents/Resources/PulseReader.icns"
chmod 644 "$app/Contents/Resources/PulseReader.icns"
cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>PulseReader</string>
    <key>CFBundleDisplayName</key>
    <string>PulseReader</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.pulsereader.PulseReader</string>
    <key>CFBundleExecutable</key>
    <string>PulseReader</string>
    <key>CFBundleIconFile</key>
    <string>PulseReader</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSLocalNetworkUsageDescription</key>
    <string>PulseReader connects to SSH servers on your network to read their logs.</string>
    <key>NSDesktopFolderUsageDescription</key>
    <string>PulseReader reads the log files you open from this folder.</string>
    <key>NSDocumentsFolderUsageDescription</key>
    <string>PulseReader reads the log files you open from this folder.</string>
    <key>NSDownloadsFolderUsageDescription</key>
    <string>PulseReader reads the log files you open from this folder.</string>
</dict>
</plist>
PLIST
cp "$program" "$inside.new"
chmod 755 "$inside.new"
mv -f "$inside.new" "$inside"
