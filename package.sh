set -eu

cd "$(dirname "$0")"
case "$(uname -s)" in
Darwin) ;;
Linux) exec sh scripts/package-linux.sh ;;
*)
  echo "PulseReader is packaged on macOS and Linux." >&2
  exit 1
  ;;
esac
if [ -n "${NOTARY_PROFILE:-}" ] && [ -z "${SIGN_IDENTITY:-}" ]; then
  echo "NOTARY_PROFILE needs SIGN_IDENTITY as well." >&2
  exit 1
fi

dist=$PWD/dist
identifier=io.github.pulsereader.PulseReader
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
built=$(cargo metadata --no-deps --format-version 1 | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$dist"
export MACOSX_DEPLOYMENT_TARGET=12.0
export CARGO_PROFILE_RELEASE_STRIP=true CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1

notarize() {
  set -- "$1" --keychain-profile "$NOTARY_PROFILE" --wait
  if [ -n "${NOTARY_KEYCHAIN:-}" ]; then
    set -- "$@" --keychain "$NOTARY_KEYCHAIN"
  fi
  xcrun notarytool submit "$@" | tee "$stage/notary.txt"
  grep -q "status: Accepted" "$stage/notary.txt"
}

for target in aarch64-apple-darwin x86_64-apple-darwin; do
  rustup target add "$target"
  cargo build --release -p pulse_app --target "$target"
done
lipo -create -output "$stage/PulseReader" \
  "$built/aarch64-apple-darwin/release/PulseReader" \
  "$built/x86_64-apple-darwin/release/PulseReader"

app=$stage/apps/PulseReader.app
sh scripts/bundle.sh "$stage/PulseReader" "$app" "$version"
chmod -R u=rwX,go=rX "$stage/apps"
xattr -cr "$app"
if [ -n "${SIGN_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$app"
else
  codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"
if [ -n "${NOTARY_PROFILE:-}" ]; then
  ditto -c -k --keepParent "$app" "$stage/app.zip"
  notarize "$stage/app.zip"
  xcrun stapler staple "$app"
fi

dmg=$dist/PulseReader-macos.dmg
mkdir -p "$stage/dmg"
ditto "$app" "$stage/dmg/PulseReader.app"
ln -s /Applications "$stage/dmg/Applications"
make_dmg() {
  hdiutil create -quiet -ov -volname PulseReader -srcfolder "$stage/dmg" -format UDZO "$dmg"
}
make_dmg || {
  sleep 10
  make_dmg
}
if [ -n "${SIGN_IDENTITY:-}" ]; then
  codesign --force --timestamp --sign "$SIGN_IDENTITY" "$dmg"
fi

pkg=$dist/PulseReader-macos.pkg
pkgbuild --analyze --root "$stage/apps" "$stage/components.plist"
plutil -replace 0.BundleIsRelocatable -bool NO "$stage/components.plist"
pkgbuild --root "$stage/apps" --component-plist "$stage/components.plist" \
  --identifier "$identifier" --version "$version" --install-location /Applications \
  "$stage/component.pkg"
cat >"$stage/requirements.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>arch</key>
    <array>
        <string>arm64</string>
        <string>x86_64</string>
    </array>
    <key>os</key>
    <array>
        <string>12.0</string>
    </array>
</dict>
</plist>
PLIST
productbuild --synthesize --product "$stage/requirements.plist" \
  --package "$stage/component.pkg" "$stage/distribution.xml"
perl -pi -e 's|(<installer-gui-script[^>]*>)|$1<title>PulseReader</title>|' "$stage/distribution.xml"
set -- --distribution "$stage/distribution.xml" --package-path "$stage"
if [ -n "${INSTALLER_IDENTITY:-}" ]; then
  set -- "$@" --timestamp --sign "$INSTALLER_IDENTITY"
fi
productbuild "$@" "$pkg"

if [ -n "${NOTARY_PROFILE:-}" ]; then
  notarize "$dmg"
  xcrun stapler staple "$dmg"
  if [ -n "${INSTALLER_IDENTITY:-}" ]; then
    notarize "$pkg"
    xcrun stapler staple "$pkg"
  fi
fi

ls -lh "$dist"
