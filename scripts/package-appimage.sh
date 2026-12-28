#!/usr/bin/env bash
# Builds the Linux version as an AppImage: one file with libmpv and the libraries it needs.
# Meant for Debian 13, where .github/workflows/build.yml runs it: the file only starts on
# systems that are at least as new as the one it's made on, and older ones lack mpv 0.38.
set -euo pipefail
cd "$(dirname "$0")/.."
# libmpv's own version number, which it got with mpv 0.38.
pkg-config --atleast-version=2.3 mpv || { echo "this needs libmpv from mpv 0.38 or newer" >&2; exit 1; }

# Error messages name source files; keep your home folder out of them.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~"
cargo build --release --locked -p app

version=$(cargo pkgid -p app | sed 's/.*[#@]//')
name="hatoplayarr-$version-linux-x86_64"
tools=target/appimage-tools
folder="target/$name"
rm -rf "$folder" "$folder.AppImage"
mkdir -p "$tools" "$folder"

# fetch URL SHA256: get a tool, unless it's there already.
fetch() {
  local file="$tools/${1##*/}"
  [ -e "$file" ] || curl -sSfL -o "$file" "$1"
  echo "$2  $file" | sha256sum --check --quiet
  chmod +x "$file"
}
fetch https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-x86_64.AppImage \
  c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d
fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
  ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
# The tools are AppImages themselves. This works without FUSE, as in a container.
export APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64

# Pixel art: a whole multiple of its 32 pixels, without blurring.
magick assets/pigeon_playarr_icon.png -sample 256x256 "$tools/hatoplayarr.png"

# These have to match the system's graphics drivers and keyboard settings, so they aren't
# included. A system that can show a window has them.
system=(libwayland-client.so.0 libxkbcommon.so.0)
# These are normally left to the system too, but not every system has them, and libmpv
# doesn't start without. PipeWire's library does come from the system, to match its sound server.
libraries=$(dirname "$(ldconfig -p | sed -n 's/.*libmpv\.so\.2 .*x86-64.* => //p' | head -1)")
bundled=(libfribidi.so.0 libjack.so.0 libusb-1.0.so.0)

"$tools/linuxdeploy-x86_64.AppImage" --appdir "$folder" \
  --executable target/release/hatoplayarr \
  --desktop-file assets/hatoplayarr.desktop \
  --icon-file "$tools/hatoplayarr.png" \
  "${system[@]/#/--exclude-library=}" \
  "${bundled[@]/#/--library=$libraries/}"
install -Dm644 README.md LICENSE -t "$folder/usr/share/doc/hatoplayarr"

# appimagetool would download the latest version of the part that starts an AppImage. Its own
# one is known.
runtime="$tools/runtime"
head -c "$("$tools/appimagetool-x86_64.AppImage" --appimage-offset)" "$tools/appimagetool-x86_64.AppImage" > "$runtime"
"$tools/appimagetool-x86_64.AppImage" --runtime-file "$runtime" "$folder" "$folder.AppImage"
echo "$folder.AppImage"
