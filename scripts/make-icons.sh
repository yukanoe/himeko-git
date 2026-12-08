#!/usr/bin/env sh
# Makes the app icons from icon/AppIcon.svg with ImageMagick (built with librsvg):
#   macos/AppIcon.png    1024 px, with the margin macOS icons keep (also the Linux icon)
#   windows/AppIcon.ico  every size Windows asks for, 16 to 256 px, edge to edge
#   icon/about/          the card Settings › About turns over, 256 px: emblem.png (with the
#                        macOS margin) and himeko.png (icon/editions/portrait, Himeko's portrait)
# Run from the repository's root after changing the SVG, and commit what it writes.
set -eu

SVG=icon/AppIcon.svg
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# 512 px viewBox at 192 dpi: 1024 px.
magick -background none -density 192 "$SVG" "$TMP/full.png"

magick "$TMP/full.png" -filter Lanczos -resize 860x860 -background none -gravity center \
    -extent 1024x1024 -depth 8 -strip macos/AppIcon.png

for size in 256 128 96 64 48 40 32 24 20 16; do
    magick "$TMP/full.png" -filter Lanczos -resize "${size}x${size}" -depth 8 -strip "$TMP/$size.png"
done
magick "$TMP"/256.png "$TMP"/128.png "$TMP"/96.png "$TMP"/64.png "$TMP"/48.png "$TMP"/40.png \
    "$TMP"/32.png "$TMP"/24.png "$TMP"/20.png "$TMP"/16.png windows/AppIcon.ico

mkdir -p icon/about
magick "$TMP/full.png" -filter Lanczos -resize 215x215 -background none -gravity center \
    -extent 256x256 -depth 8 -strip icon/about/emblem.png
magick icon/editions/portrait/AppIcon.png -filter Lanczos -resize 256x256 -depth 8 -strip \
    icon/about/himeko.png
