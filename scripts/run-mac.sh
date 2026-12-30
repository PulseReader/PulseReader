#!/bin/sh
set -e

here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
cargo build -p pulse_app
target=${CARGO_TARGET_DIR:-$(cargo metadata --no-deps --format-version 1 | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')}
program=$target/debug/PulseReader

app=$(dirname "$program")/bundle/PulseReader.app
inside=$app/Contents/MacOS/PulseReader
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)

sh "$here/scripts/bundle.sh" "$program" "$app" "$version"
touch "$app"
register=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
if [ -x "$register" ]; then "$register" -f "$app" || true; fi

exec "$inside" "$@"
