#!/usr/bin/env bash
# Makes the README's screens: the real UI with real songs and their covers.
#
#   tools/readme-shots.sh
#
# hum draws each screen into HTML (`hum __snapshot --real`), headless Chrome
# takes it at 2x, and cwebp writes docs/assets/readme/<name>.webp. Covers come
# from Apple's iTunes Search API and are cached in target/readme-shots/covers.
# It also writes website/public/widths.json, the hero screen at every width, for
# the website's resizable window.
# Needs Google Chrome and cwebp (`brew install webp`). macOS paths below.
set -euo pipefail
cd "$(dirname "$0")/.."

chrome="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
work=target/readme-shots
out=docs/assets/readme

cargo build --release --quiet
./target/release/hum __snapshot --real "$work"
mkdir -p "$out"
while read -r name w h; do
  "$chrome" --headless=new --disable-gpu --hide-scrollbars --allow-file-access-from-files \
    --force-device-scale-factor=2 --default-background-color=00000000 \
    --window-size="$w,$h" --screenshot="$work/$name.png" "file://$PWD/$work/$name.html" 2>/dev/null
  cwebp -quiet -q 90 -alpha_q 100 "$work/$name.png" -o "$out/$name.webp"
  echo "$out/$name.webp"
done < "$work/sizes.txt"
./target/release/hum __snapshot --widths "$work/covers" website/public/widths.json
