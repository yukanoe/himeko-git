#!/usr/bin/env sh
# Makes the app icons from icon/AppIcon.svg with ImageMagick (built with librsvg):
#   macos/AppIcon.png    1024 px, the disc on a grey tile on Apple's grid (also the Linux icon)
#   windows/AppIcon.ico  every size Windows asks for, 16 to 256 px, the same tile edge to edge
#   icon/about/          the card Settings › About turns over, 256 px: emblem.png (with the
#                        macOS margin) and himeko.png (icon/editions/portrait, Himeko's portrait)
# Run from the repository's root after changing the SVG, and commit what it writes.
set -eu

SVG=icon/AppIcon.svg
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# 512 px viewBox at 192 dpi: 1024 px.
magick -background none -density 192 "$SVG" "$TMP/full.png"

# The disc on a light grey rounded tile, the way macOS 26 shows an icon that is not its own
# rounded square; macOS and Windows both get it, so the app looks the same everywhere.
magick -size 1024x1024 gradient:'#e4e4e4'-'#c2c2c2' \
    \( -size 1024x1024 xc:none -fill white -draw 'roundrectangle 4,4 1019,1019 226,226' \) \
    -alpha off -compose CopyOpacity -composite \
    \( -size 1024x1024 xc:none -fill none -stroke '#b5b5b5' -strokewidth 6 \
        -draw 'roundrectangle 6,6 1017,1017 226,226' \) -compose Over -composite \
    \( -size 1024x1024 xc:none -fill none -stroke '#ffffffcc' -strokewidth 5 \
        -draw 'roundrectangle 13,13 1010,1010 218,218' \) -compose Over -composite \
    \( "$TMP/full.png" -filter Lanczos -resize 740x740 \) -gravity center -compose Over -composite \
    -colorspace sRGB PNG32:"$TMP/tile.png"

# macOS: the tile on Apple's grid, 824 px in a 1024 px canvas.
magick "$TMP/tile.png" -filter Lanczos -resize 824x824 -background none -gravity center \
    -extent 1024x1024 -depth 8 -strip PNG32:macos/AppIcon.png

for size in 256 128 96 64 48 40 32 24 20 16; do
    magick "$TMP/tile.png" -filter Lanczos -resize "${size}x${size}" -depth 8 -strip "PNG32:$TMP/$size.png"
done
magick "$TMP"/256.png "$TMP"/128.png "$TMP"/96.png "$TMP"/64.png "$TMP"/48.png "$TMP"/40.png \
    "$TMP"/32.png "$TMP"/24.png "$TMP"/20.png "$TMP"/16.png windows/AppIcon.ico

mkdir -p icon/about
magick "$TMP/full.png" -filter Lanczos -resize 215x215 -background none -gravity center \
    -extent 256x256 -depth 8 -strip icon/about/emblem.png
magick icon/editions/portrait/AppIcon.png -filter Lanczos -resize 256x256 -depth 8 -strip \
    icon/about/himeko.png
