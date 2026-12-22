#!/usr/bin/env bash
# Builds the Windows version and zips it with everything it needs to run:
#   nix-shell windows.nix --run scripts/package-windows.sh
set -euo pipefail
cd "$(dirname "$0")/.."
: "${WINDOWS_DLLS:?run this in the Windows shell: nix-shell windows.nix --run scripts/package-windows.sh}"

# Error messages name source files; keep your home folder out of them.
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS+=" --remap-path-prefix=$HOME=~"
target=x86_64-pc-windows-gnu
cargo build --release --locked -p app --target "$target"

version=$(cargo pkgid -p app | sed 's/.*[#@]//')
name="hatoplayarr-$version-windows-x86_64"
folder="target/$name"
rm -rf "$folder" "$folder.zip"
mkdir "$folder"
# shellcheck disable=SC2086 # a list
cp "target/$target/release/hatoplayarr.exe" $WINDOWS_DLLS README.md LICENSE "$folder"
cp "$VULKAN_LICENSE" "$folder/LICENSE-vulkan.txt"
chmod u+w "$folder"/*
cat > "$folder/DLLS.txt" <<TEXT
libmpv-2.dll plays the audio. It's part of mpv (https://mpv.io), licensed under the GNU
General Public License (see LICENSE), and comes unchanged from
https://github.com/shinchiro/mpv-winbuild-cmake, which has the build scripts.
mpv's source code: https://github.com/mpv-player/mpv

vulkan-1.dll is the Khronos Vulkan loader, which libmpv-2.dll needs to start. It's licensed
under the Apache License 2.0 (see LICENSE-vulkan.txt).
Its source code: https://github.com/KhronosGroup/Vulkan-Loader
TEXT

# Windows doesn't have the compiler's libraries ("lib*.dll", "mcf*.dll") or Vulkan, and the
# app can't start if one is missing.
for file in "$folder"/*.exe "$folder"/*.dll; do
  for dll in $("${target%%-*}-w64-mingw32-objdump" -p "$file" |
    sed -nE 's/^\s*DLL Name: ((lib|mcf|vulkan).*)$/\1/pI'); do
    [ -e "$folder/$dll" ] || { echo "${file##*/} needs $dll, which isn't in the zip" >&2; exit 1; }
  done
done

(cd target && zip -qr "$name.zip" "$name")
echo "$folder.zip"
