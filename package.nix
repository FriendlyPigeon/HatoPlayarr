# The installable package, with a launcher entry and icons:
#   pkgs.callPackage ./package.nix { }
{ lib
, rustPlatform
, pkg-config
, imagemagick
, aws-lc
, dbus
, mpv-unwrapped
, xdg-utils
, libGL
, libx11
, libxcursor
, libxi
, libxkbcommon
, libxrandr
, vulkan-loader
, wayland
}:

let
  # Loaded while running by winit and wgpu, so the linker doesn't know about them.
  runtimeLibs = [
    vulkan-loader
    libGL
    libxkbcommon
    wayland
    libx11
    libxcursor
    libxi
    libxrandr
  ];
in
rustPlatform.buildRustPackage {
  pname = "hatoplayarr";
  version = (lib.importTOML ./Cargo.toml).workspace.package.version;

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./crates ./assets ];
  };
  cargoLock.lockFile = ./Cargo.lock;
  cargoBuildFlags = [ "-p" "app" ];
  # `cargo test --workspace` runs the tests; here they would double the build time.
  doCheck = false;

  nativeBuildInputs = [
    imagemagick
    pkg-config
  ];
  buildInputs = [ aws-lc dbus mpv-unwrapped ];

  postPatch = ''
    substituteInPlace crates/app/src/services.rs \
      --replace-fail '"xdg-open"' '"${lib.getExe' xdg-utils "xdg-open"}"'
  '';

  postInstall = ''
    install -Dm644 assets/hatoplayarr.desktop -t $out/share/applications
    # Pixel art: whole multiples of its 32 pixels, without blurring.
    for size in 32 64 128 256 512; do
      folder=$out/share/icons/hicolor/''${size}x$size/apps
      mkdir -p $folder
      magick assets/pigeon_playarr_icon.png -sample ''${size}x$size $folder/hatoplayarr.png
    done
  '';

  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibs} $out/bin/hatoplayarr
  '';

  meta = {
    description = "Desktop music player for Navidrome that gets missing albums via Lidarr";
    homepage = "https://github.com/FriendlyPigeon/HatoPlayarr";
    license = lib.licenses.gpl3Only;
    mainProgram = "hatoplayarr";
    platforms = lib.platforms.linux;
  };
}
