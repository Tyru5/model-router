#!/usr/bin/env bash
# Regenerates every raster icon from the two SVG sources:
#   desktop/src-tauri/icons/icon.svg  app icon on Apple's macOS grid (bundle, README, DMG)
#   site/icon.svg                     full-bleed tile (favicons, web manifest)
# Needs rsvg-convert (librsvg) and ImageMagick; run from anywhere.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
icons="$root/desktop/src-tauri/icons"
site="$root/site"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

render() { rsvg-convert -w "$2" -h "$2" "$1" -o "$3"; }

# Bundle icons: `tauri icon` writes the .icns and every PNG size from one 1024 px PNG.
render "$icons/icon.svg" 1024 "$work/app.png"
(cd "$root/desktop" && pnpm tauri icon "$work/app.png" -o "$work/out" >/dev/null 2>&1)
cp "$work/out/"{32x32.png,128x128.png,128x128@2x.png,icon.icns} "$icons/"
cp "$work/app.png" "$icons/icon.png"
cp "$work/app.png" "$root/docs/assets/model-router-icon.png"

# Site: favicons and manifest icons from the full-bleed tile.
render "$site/icon.svg" 32 "$site/favicon-32x32.png"
render "$site/icon.svg" 180 "$site/icon.png"
render "$site/icon.svg" 192 "$site/icon-192.png"
render "$site/icon.svg" 512 "$site/icon-512.png"
for size in 16 32 48; do render "$site/icon.svg" "$size" "$work/fav-$size.png"; done
convert "$work/fav-48.png" "$work/fav-32.png" "$work/fav-16.png" "$site/favicon.ico"

echo "Icons regenerated. site/og.png embeds the tile too; re-export it if the glyph changed."
