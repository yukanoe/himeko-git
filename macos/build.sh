#!/bin/bash
# Builds the app and wraps it in target/macos/HimekoGit.app, ad-hoc signed (it runs on this
# Mac; macos/make-dmg.sh signs it properly for others).
#   macos/build.sh                   this Mac's architecture
#   HIMEKO_UNIVERSAL=1 macos/build.sh  Apple silicon and Intel in one app (needs both targets:
#                                    rustup target add aarch64-apple-darwin x86_64-apple-darwin)
# The icon is made from macos/AppIcon.png (1024×1024) when there is one.
set -euo pipefail
cd "$(dirname "$0")/.."

export MACOSX_DEPLOYMENT_TARGET=12.0 # as LSMinimumSystemVersion in Info.plist
OUT=target/macos
APP="$OUT/HimekoGit.app"
BIN=himeko-git

if [ "${HIMEKO_UNIVERSAL:-0}" = 1 ]; then
    echo "==> Build (Apple silicon and Intel)"
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --release -p himeko-app --target "$target"
    done
    mkdir -p "$OUT"
    lipo -create "target/aarch64-apple-darwin/release/$BIN" "target/x86_64-apple-darwin/release/$BIN" \
        -output "$OUT/$BIN"
    EXE="$OUT/$BIN"
else
    echo "==> Build"
    cargo build --release -p himeko-app
    EXE="target/release/$BIN"
fi

echo "==> Bundle"
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
[ -n "$VERSION" ] || { echo "no version in [workspace.package] of Cargo.toml" >&2; exit 1; }
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$EXE" "$APP/Contents/MacOS/$BIN"
sed "s/__VERSION__/$VERSION/g" macos/Info.plist > "$APP/Contents/Info.plist"
plutil -lint -s "$APP/Contents/Info.plist"
# The licenses: the app's own and those of what it is built from.
cp LICENSE NOTICE THIRD-PARTY-LICENSES.md "$APP/Contents/Resources/"

# The icon: every size macOS asks for, from the one 1024 px picture (made again only when it changes).
LOGO=macos/AppIcon.png
ICNS="$OUT/AppIcon.icns"
if [ -f "$LOGO" ]; then
    if [ ! -f "$ICNS" ] || [ "$LOGO" -nt "$ICNS" ]; then
        SET="$OUT/AppIcon.iconset"
        rm -rf "$SET"
        mkdir -p "$SET"
        for size in 16 32 128 256 512; do
            sips -z "$size" "$size" "$LOGO" --out "$SET/icon_${size}x${size}.png" >/dev/null
            sips -z $((size * 2)) $((size * 2)) "$LOGO" --out "$SET/icon_${size}x${size}@2x.png" >/dev/null
        done
        iconutil -c icns "$SET" -o "$ICNS"
        rm -rf "$SET"
    fi
    cp "$ICNS" "$APP/Contents/Resources/AppIcon.icns"
else
    echo "no $LOGO: the app gets macOS's generic icon" >&2
fi

codesign --force --sign - "$APP"
echo "$APP (version $VERSION, $(lipo -archs "$APP/Contents/MacOS/$BIN"))"
