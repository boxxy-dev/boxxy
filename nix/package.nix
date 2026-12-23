{
  lib,
  rustPlatform,
  makeWrapper,
  alsa-lib,
  fontconfig,
  freetype,
  glib,
  gst_all_1,
  libpulseaudio,
  libx11,
  libxcb,
  libxkbcommon,
  vulkan-loader,
  wayland,
  gitHash ? "unknown",
}:

let
  metadata = builtins.fromTOML (builtins.readFile ../Cargo.toml);

  # Rune opens these at run time, so the binary does not link to them.
  runtimeLibs = [
    alsa-lib
    fontconfig
    freetype
    glib
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    libpulseaudio
    libx11
    libxcb
    libxkbcommon
    vulkan-loader
    wayland
  ];

  gstPlugins = [
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-good
    gst_all_1.gst-libav
  ];
in
rustPlatform.buildRustPackage {
  pname = "boxxy-terminal";
  version = metadata.workspace.package.version;

  src = lib.cleanSource ../.;
  cargoLock = {
    lockFile = ../Cargo.lock;
    # Rune comes from git, at the revision in Cargo.lock.
    allowBuiltinFetchGit = true;
  };

  nativeBuildInputs = [
    makeWrapper
  ];

  buildFeatures = [
    "boxxy-app/disable-self-update"
  ];

  cargoBuildFlags = [
    "-p"
    "boxxy-app"
    "-p"
    "boxxy-agent"
  ];

  # Bake the git commit hash into the binary so Preferences -> About,
  # the daemon version check, and the "What's New" dialog work in Nix builds.
  env = {
    GIT_HASH = gitHash;
  };

  doCheck = false;

  postInstall = ''
    install -Dm644 flatpak/dev.boxxy.BoxxyTerminal.desktop \
      $out/share/applications/dev.boxxy.BoxxyTerminal.desktop
    install -Dm644 flatpak/dev.boxxy.BoxxyTerminal.metainfo.xml \
      $out/share/metainfo/dev.boxxy.BoxxyTerminal.metainfo.xml
    install -Dm644 resources/icons/dev.boxxy.BoxxyTerminal.png \
      $out/share/icons/hicolor/256x256/apps/dev.boxxy.BoxxyTerminal.png
  '';

  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibs} $out/bin/boxxy-terminal
    wrapProgram $out/bin/boxxy-terminal \
      --prefix GST_PLUGIN_SYSTEM_PATH_1_0 : ${lib.makeSearchPath "lib/gstreamer-1.0" gstPlugins}
  '';

  meta = {
    description = metadata.workspace.package.description;
    homepage = "https://boxxy.dev";
    changelog = "https://boxxy.dev/releases/";
    license = lib.licenses.mit;
    mainProgram = "boxxy-terminal";
    platforms = lib.platforms.linux;
    maintainers = with lib.maintainers; [ mrdev023 ];
  };
}
