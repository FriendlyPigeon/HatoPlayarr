# Dev shell for NixOS. The Rust toolchain itself comes from the system
# (rustc/cargo 1.100); this shell provides the native libraries.
{ pkgs ? import <nixpkgs> { } }:

let
  # Loaded at runtime by winit/wgpu (dlopen), so they must be on LD_LIBRARY_PATH.
  runtimeLibs = with pkgs; [
    vulkan-loader
    libGL
    libxkbcommon
    wayland
    libx11
    libxcursor
    libxi
    libxrandr
    dbus
  ];
in
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [
    pkg-config
    cmake # aws-lc-sys (rustls crypto provider) may need it
  ];

  buildInputs = with pkgs; [
    mpv-unwrapped # libmpv + mpv.pc for the libmpv2 crate
    dbus # MPRIS / Secret Service
  ] ++ runtimeLibs;

  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (runtimeLibs ++ [ pkgs.mpv-unwrapped ]);
  RUST_LOG = "info,desktop_player=debug";
}
