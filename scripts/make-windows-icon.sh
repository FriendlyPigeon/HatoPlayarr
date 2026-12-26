#!/usr/bin/env bash
# Makes the Windows program's icon from the pixel art. Run it again when that changes:
#   nix-shell -p imagemagick --run scripts/make-windows-icon.sh
set -euo pipefail
cd "$(dirname "$0")/../assets"

art=pigeon_playarr_icon.png
# Enlarged by repeating pixels. The sizes in between (24, 48) are then averaged down from a
# whole multiple, which keeps every pixel of the drawing equally big.
magick \
  \( "$art" -scale 50% \) \
  \( "$art" -scale 300% -scale 25% \) \
  "$art" \
  \( "$art" -scale 300% -scale 50% \) \
  \( "$art" -scale 200% \) \
  \( "$art" -scale 800% \) \
  hatoplayarr.ico
