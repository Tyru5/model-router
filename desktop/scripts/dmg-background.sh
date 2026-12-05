#!/usr/bin/env bash
# Renders the DMG install window background:
#   desktop/src-tauri/dmg/background.svg -> background.png (1320x816 px, 144 dpi)
# 144 dpi makes Finder show it at 660x408 pt on Retina and non-Retina displays.
# The density is set so pHYs stores 5670 px/m (~144.02 dpi); 143.99 dpi can add a
# phantom scrollbar. Text is set in Geist: the bundled woff2 is converted to TTF
# (fontTools, via uv) and exposed to rsvg-convert through a private fontconfig.
# Needs rsvg-convert (librsvg), ImageMagick, uv, and `pnpm install` in desktop/.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
dmg="$root/desktop/src-tauri/dmg"
woff2="$root/desktop/node_modules/@fontsource-variable/geist/files/geist-latin-wght-normal.woff2"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

[[ -f "$woff2" ]] || { echo "Missing $woff2; run pnpm install in desktop/." >&2; exit 1; }

mkdir -p "$work/fonts" "$work/cache"
uv run --quiet --no-project --with fonttools --with brotli python3 -I -c '
import sys
from fontTools.ttLib import TTFont
font = TTFont(sys.argv[1])
font.flavor = None
font.save(sys.argv[2])
' "$woff2" "$work/fonts/Geist.ttf"

cat >"$work/fonts.conf" <<EOF
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig>
  <dir>$work/fonts</dir>
  <cachedir>$work/cache</cachedir>
</fontconfig>
EOF
export FONTCONFIG_FILE="$work/fonts.conf"

# Fail rather than ship a fallback face.
match="$(fc-match -f '%{family}' 'Geist:weight=600')"
[[ "$match" == Geist* ]] || { echo "Geist not found by fontconfig (got: $match)" >&2; exit 1; }

rsvg-convert -w 1320 -h 816 "$dmg/background.svg" -o "$work/background.png"
convert "$work/background.png" -alpha off \
  -units PixelsPerCentimeter -density 56.7 \
  -define png:exclude-chunks=date,time \
  "$dmg/background.png"

echo "Wrote $dmg/background.png"
