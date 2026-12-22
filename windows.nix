# Shell for building the Windows version on Linux. Rust itself comes from rustup, which
# needs the target once: `rustup target add x86_64-pc-windows-gnu`.
# cargo builds for Windows by default in here, and runs programs and tests in Wine.
{ pkgs ? import <nixpkgs> { } }:

let
  # Rust's `-gnu` target uses the msvcrt C library.
  cross = pkgs.pkgsCross.mingw-msvcrt-x86_64;

  # libmpv-2.dll and the import library to link against. For CPUs without AVX2 too, unlike
  # the "v3" builds.
  libmpv = pkgs.stdenvNoCC.mkDerivation rec {
    pname = "libmpv-windows";
    version = "20261210";
    src = pkgs.fetchurl {
      url = "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/${version}/mpv-dev-x86_64-${version}-git-afd386480c.7z";
      sha256 = "9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5";
    };
    nativeBuildInputs = [ pkgs.p7zip ];
    unpackPhase = "7z x $src";
    installPhase = "mkdir $out && cp -r include libmpv.dll.a libmpv-2.dll $out";
    dontFixup = true;
  };
in
cross.mkShell {
  depsBuildBuild = [ pkgs.stdenv.cc ]; # for build scripts, which run on this machine
  nativeBuildInputs = [
    pkgs.cmake # aws-lc-sys (rustls crypto provider)
    pkgs.nasm # aws-lc-sys
    pkgs.zip
  ];
  buildInputs = [ cross.windows.pthreads ];

  # Started from the Linux shell (direnv), its libraries would end up in here too.
  NIX_CFLAGS_COMPILE = "";
  NIX_LDFLAGS = "";
  PKG_CONFIG_PATH = "";

  CARGO_BUILD_TARGET = "x86_64-pc-windows-gnu";
  CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = "${cross.stdenv.cc.targetPrefix}cc";
  CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS = "-L native=${libmpv}";
  CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER = "${pkgs.wineWow64Packages.stable}/bin/wine";
  HOST_CC = "cc";

  # For scripts/package-windows.sh. libmpv needs vulkan-1.dll to load at all, and only
  # graphics drivers install that, so it comes along.
  WINDOWS_DLLS = "${libmpv}/libmpv-2.dll ${cross.vulkan-loader}/bin/vulkan-1.dll";
  VULKAN_LICENSE = "${cross.vulkan-loader.src}/LICENSE.txt";

  # Wine finds libmpv-2.dll here (and has its own vulkan-1.dll), and doesn't offer to install Mono or add menu entries.
  WINEPATH = "Z:${builtins.replaceStrings [ "/" ] [ "\\" ] "${libmpv}"}";
  WINEDLLOVERRIDES = "mscoree,mshtml=;winemenubuilder.exe=d";
  WINEDEBUG = "-all";
  shellHook = ''
    # Not ~/.wine, which may be in use for other things.
    export WINEPREFIX="''${WINEPREFIX:-${toString ./target/wine}}"
  '';
}
