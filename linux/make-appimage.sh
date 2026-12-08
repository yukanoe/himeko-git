#!/bin/bash
# Builds the app and packs it with Velopack: target/linux/Releases/HimekoGit.AppImage, which runs
# without installing and updates itself, and the package (.nupkg, releases.linux.json) updates
# come from. x86_64 only.
#   linux/make-appimage.sh
# Needs vpk, the same version as the velopack crate in crates/himeko-app/Cargo.toml:
#   dotnet tool install -g vpk --version 1.2.161
# and the libraries GPUI builds against (Debian and Ubuntu names; see docs/development.md).
set -euo pipefail
cd "$(dirname "$0")/.."

command -v vpk >/dev/null || { echo "no vpk: dotnet tool install -g vpk --version 1.2.161" >&2; exit 1; }

echo "==> Build"
cargo build --release --locked -p himeko-app

echo "==> Pack"
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
[ -n "$VERSION" ] || { echo "no version in [workspace.package] of Cargo.toml" >&2; exit 1; }
PUBLISH=target/linux/publish
rm -rf "$PUBLISH"
mkdir -p "$PUBLISH"
cp target/release/himeko-git LICENSE NOTICE THIRD-PARTY-LICENSES.md "$PUBLISH/"
# The icon: the same 1024 px picture as the Mac app's.
vpk pack -u HimekoGit -v "$VERSION" -p "$PUBLISH" -e himeko-git --packTitle HimekoGit \
    -i macos/AppIcon.png --categories Development -o target/linux/Releases
rm -rf "$PUBLISH"
ls -l target/linux/Releases
