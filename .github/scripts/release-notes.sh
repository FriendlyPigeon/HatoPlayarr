#!/usr/bin/env bash
# What a release's page says: how to install it, and what changed since the one before.
#   release-notes.sh TAG
set -euo pipefail
tag=$1
version=${tag#v}
link="https://github.com/${GITHUB_REPOSITORY:-FriendlyPigeon/HatoPlayarr}"
cat <<TEXT
## Download

- **Windows** (64-bit, experimental): \`hatoplayarr-$version-windows-x86_64.zip\`. Unpack it
  anywhere and start \`hatoplayarr.exe\`. It isn't signed, so Windows may ask for confirmation.
- **Linux:** \`hatoplayarr-$version-linux-x86_64.AppImage\`. Make it executable and start it.
  It needs Debian 13, Ubuntu 26.04 or something as new.
- **NixOS:** see the [README]($link#install-on-nixos).

TEXT

# The newest tag before this one that it builds on.
if previous=$(git describe --tags --abbrev=0 --match 'v*' "$tag^" 2>/dev/null); then
  echo "## Changes since $previous"
  echo
  git log --no-merges --reverse --format='- %s' "$previous..$tag"
else
  echo "This is the first release. The [README]($link#features) lists what it can do."
fi
