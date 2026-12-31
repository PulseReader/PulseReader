set -eu

cd "$(dirname "$0")/.."
dist=$PWD/dist
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
built=$(cargo metadata --no-deps --format-version 1 | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
case "$(uname -m)" in
x86_64 | amd64)
  arch=x86_64
  debian=amd64
  ;;
aarch64 | arm64)
  arch=aarch64
  debian=arm64
  ;;
*)
  echo "PulseReader is packaged for x86_64 and arm64 Linux." >&2
  exit 1
  ;;
esac
export CARGO_PROFILE_RELEASE_STRIP=true CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
cargo build --release -p pulse_app

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$dist"

files=$stage/PulseReader
mkdir -p "$files"
cp "$built/release/PulseReader" "$files/pulsereader"
cp linux/PulseReader.desktop linux/install.sh "$files/"
cp docs/logo.svg "$files/PulseReader.svg"
chmod 755 "$files/pulsereader" "$files/install.sh"
chmod 644 "$files/PulseReader.desktop" "$files/PulseReader.svg"
tar -czf "$dist/PulseReader-linux-$arch.tar.gz" -C "$stage" --owner=0 --group=0 PulseReader

if ! command -v dpkg-shlibdeps >/dev/null 2>&1; then
  echo "dpkg-dev isn't installed, so only the .tar.gz was made." >&2
  exit 0
fi
root=$stage/deb
mkdir -p "$root/DEBIAN"
install -Dm755 "$files/pulsereader" "$root/usr/bin/pulsereader"
install -Dm644 "$files/PulseReader.desktop" "$root/usr/share/applications/PulseReader.desktop"
install -Dm644 "$files/PulseReader.svg" "$root/usr/share/icons/hicolor/scalable/apps/PulseReader.svg"
mkdir -p "$stage/shlibs/debian"
printf 'Source: pulsereader\n\nPackage: pulsereader\nArchitecture: any\n' >"$stage/shlibs/debian/control"
needed=$(cd "$stage/shlibs" && dpkg-shlibdeps -O "$files/pulsereader" | sed -n 's/^shlibs:Depends=//p')
cat >"$root/DEBIAN/control" <<END
Package: pulsereader
Version: $version
Architecture: $debian
Maintainer: PulseReader
Depends: $needed, libwayland-client0, libwayland-cursor0, libwayland-egl1, libvulkan1, libfontconfig1
Recommends: mesa-vulkan-drivers, fonts-dejavu-core, gnome-keyring | kwalletmanager
Section: devel
Priority: optional
Homepage: https://pulsereader.github.io
Description: Log file viewer
 Read rotated log files, search them, filter them by time and follow servers
 over SSH.
END
dpkg-deb --build --root-owner-group "$root" "$dist/PulseReader-linux-$arch.deb"

ls -lh "$dist"
