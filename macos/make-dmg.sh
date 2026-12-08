#!/bin/bash
# Packs target/macos/HimekoGit.app into target/macos/HimekoGit.dmg: the app and a link to
# /Applications to drag it onto. Run macos/build.sh first. APP names another app to pack (the
# release workflow packs the one vpk made, with Velopack's updater in it).
#
# Signing and notarization happen by themselves when this Mac is set up for them:
#   - a "Developer ID Application" certificate in the keychain (Xcode › Settings › Accounts ›
#     Manage Certificates), or SIGN_ID set to the identity to use;
#   - a notarytool profile named "himeko-git" (or NOTARY_PROFILE), made once with
#     xcrun notarytool store-credentials himeko-git --apple-id … --team-id …
# Without the certificate the app keeps build.sh's ad-hoc signature: whoever downloads it has
# to allow it once (System Settings › Privacy & Security › Open Anyway).
set -euo pipefail
cd "$(dirname "$0")/.."

APP="${APP:-target/macos/HimekoGit.app}"
OUT=target/macos/HimekoGit.dmg
PROFILE="${NOTARY_PROFILE:-himeko-git}"
[ -d "$APP" ] || { echo "no $APP: run macos/build.sh first" >&2; exit 1; }
VERSION="$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$APP/Contents/Info.plist")"

# (by its SHA-1, which survives the shell whatever letters the certificate's name has)
ID="${SIGN_ID:-$(security find-identity -v -p codesigning | awk '/"Developer ID Application: / { print $2; exit }')}"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
ditto "$APP" "$STAGE/HimekoGit.app"

if [ -n "$ID" ]; then
    # The hardened runtime and a secure timestamp are what notarization asks for. The app needs
    # no entitlements: it is native code that only starts git.
    echo "==> Signing with $ID"
    codesign --force --options runtime --timestamp --sign "$ID" "$STAGE/HimekoGit.app"
    codesign --verify --strict --deep "$STAGE/HimekoGit.app"
else
    echo "no Developer ID certificate: the app stays ad-hoc signed and is not notarized" >&2
fi

echo "==> Disk image"
ln -s /Applications "$STAGE/Applications"
rm -f "$OUT"
hdiutil create -volname HimekoGit -srcfolder "$STAGE" -fs APFS -format ULFO -quiet "$OUT"

if [ -n "$ID" ]; then
    codesign --force --timestamp --sign "$ID" "$OUT"
    if xcrun notarytool history --keychain-profile "$PROFILE" >/dev/null 2>&1; then
        echo "==> Notarizing (usually a few minutes)"
        xcrun notarytool submit "$OUT" --keychain-profile "$PROFILE" --wait
        # The ticket goes into the image, so it opens without a network check too.
        xcrun stapler staple "$OUT"
        xcrun stapler validate "$OUT"
        spctl --assess --type open --context context:primary-signature -v "$OUT"
    else
        echo "no notarytool profile \"$PROFILE\": signed but not notarized" >&2
    fi
fi

echo "$OUT ($(du -h "$OUT" | cut -f1 | tr -d ' '), version $VERSION)"
