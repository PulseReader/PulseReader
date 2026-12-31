set -eu

cd "$(dirname "$0")"
prefix=${PREFIX:-$HOME/.local}
install -Dm755 pulsereader "$prefix/bin/pulsereader"
install -Dm644 PulseReader.svg "$prefix/share/icons/hicolor/scalable/apps/PulseReader.svg"
mkdir -p "$prefix/share/applications"
sed "s|^Exec=.*|Exec=\"$prefix/bin/pulsereader\"|" PulseReader.desktop >"$prefix/share/applications/PulseReader.desktop"
echo "Installed PulseReader in $prefix/bin. Open it from your app menu."
case ":$PATH:" in
*":$prefix/bin:"*) ;;
*) echo "To run it by name, add this to your shell's settings: export PATH=\"$prefix/bin:\$PATH\"" ;;
esac
