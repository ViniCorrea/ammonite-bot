#!/usr/bin/env bash
# Screenshot da UI com o Edge do Windows em modo headless (interop do WSL).
set -euo pipefail
url="${1:-http://localhost:5173/}"
out="$(realpath -m "${2:-screenshot.png}")"
edge="/mnt/c/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"
wtemp="$(cd /mnt/c && cmd.exe /c 'echo %TEMP%' 2>/dev/null | tr -d '\r')"
ltemp="$(wslpath -u "$wtemp")"
rm -f "$ltemp/ui-shot.png"
(cd /mnt/c && timeout 120 "$edge" --headless=new --disable-gpu --hide-scrollbars --window-size="${SIZE:-1440,900}" \
  --user-data-dir="$wtemp\\edge-headless-ui" --timeout=8000 --screenshot="$wtemp\\ui-shot.png" "$url" >/dev/null 2>&1)
cp "$ltemp/ui-shot.png" "$out"
echo "$out"
