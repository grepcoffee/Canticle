#!/usr/bin/env bash
# Regenerates the app icon rasters and Canticle.icns from the hand-written SVGs in assets/icon.
#
#   scripts/build-icon.sh
#
# 16 px comes from canticle-icon-16.svg, 32 px and 16@2x from canticle-icon-32.svg, and every
# larger size from the master canticle-icon.svg. Needs macOS (iconutil) and one rasterizer:
# rsvg-convert if it is on PATH, otherwise headless Chromium through Playwright, found in
# $PLAYWRIGHT_DIR (default ~/tools/playwright; a folder with node_modules/playwright).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
icon="$root/assets/icon"
master="$icon/canticle-icon.svg"
small32="$icon/canticle-icon-32.svg"
small16="$icon/canticle-icon-16.svg"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
set_dir="$work/Canticle.iconset"
mkdir -p "$set_dir"

# Jobs: <svg> <size> <out.png>
jobs=(
  "$small16" 16 "$set_dir/icon_16x16.png"
  "$small32" 32 "$set_dir/icon_16x16@2x.png"
  "$small32" 32 "$set_dir/icon_32x32.png"
  "$master" 64 "$set_dir/icon_32x32@2x.png"
  "$master" 128 "$set_dir/icon_128x128.png"
  "$master" 256 "$set_dir/icon_128x128@2x.png"
  "$master" 256 "$set_dir/icon_256x256.png"
  "$master" 512 "$set_dir/icon_256x256@2x.png"
  "$master" 512 "$set_dir/icon_512x512.png"
  "$master" 1024 "$set_dir/icon_512x512@2x.png"
)

if command -v rsvg-convert >/dev/null 2>&1; then
  for ((i = 0; i < ${#jobs[@]}; i += 3)); do
    rsvg-convert -w "${jobs[i+1]}" -h "${jobs[i+1]}" -o "${jobs[i+2]}" "${jobs[i]}"
  done
else
  export PLAYWRIGHT_DIR="${PLAYWRIGHT_DIR:-$HOME/tools/playwright}"
  node "$root/scripts/icon/render.mjs" "${jobs[@]}"
fi

iconutil -c icns -o "$icon/Canticle.icns" "$set_dir"
cp "$set_dir/icon_512x512@2x.png" "$icon/canticle.png"       # 1024 px master raster
cp "$set_dir/icon_256x256.png" "$icon/canticle-256.png"       # window/Dock icon outside the bundle, README
cp "$set_dir/icon_256x256.png" "$root/docs/assets/canticle-icon.png" # GitHub Pages favicon and Vision image
echo "Wrote $icon/Canticle.icns, canticle.png, canticle-256.png and docs/assets/canticle-icon.png"
