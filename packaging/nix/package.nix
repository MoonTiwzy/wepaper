{
  lib,
  rustPlatform,
  makeWrapper,
  pkg-config,
  wrapGAppsHook4,
  wayland,
  gtk4,
  gtk4-layer-shell,
  webkitgtk_6_0,
  glib-networking,
  gst_all_1,
  libglvnd,
  vulkan-loader,
  mpv-unwrapped,
  ffmpeg,
  pulseaudio,
  fontconfig,
}:

rustPlatform.buildRustPackage {
  pname = "wepaper";
  version = (lib.importTOML ../../Cargo.toml).workspace.package.version;

  src = lib.cleanSourceWith {
    src = ../..;
    filter = path: type: !(type == "directory" && builtins.elem (baseNameOf path) [ "target" ".git" ]);
  };

  cargoLock.lockFile = ../../Cargo.lock;

  nativeBuildInputs = [
    pkg-config
    makeWrapper
    wrapGAppsHook4
  ];
  # The last four are the web wallpaper plugin's: a browser engine in a layer of its own.
  buildInputs = [
    wayland
    gtk4
    gtk4-layer-shell
    webkitgtk_6_0
    glib-networking
    # What a page's sound and video go through: without these the browser engine's
    # process ends as soon as a page plays anything. The wrapper puts them on
    # GStreamer's plugin path.
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-good
    gst_all_1.gst-plugins-bad
    gst_all_1.gst-libav
  ];

  # The plugin is a program of its own and not a default member of the workspace:
  # without it web wallpapers have nothing to draw them.
  cargoBuildFlags = [
    "-p"
    "wepaper"
    "-p"
    "wepaper-web"
  ];

  # Wrapped by hand below: the daemon needs none of what a GTK program does.
  dontWrapGApps = true;

  # The tests that matter need a GPU and a Wallpaper Engine install; the rest are
  # run by CI.
  doCheck = false;

  postInstall = ''
    mkdir -p $out/share/wepaper
    cp -r plugins $out/share/wepaper/plugins
    install -Dm644 packaging/systemd/wepaper.service $out/lib/systemd/user/wepaper.service
    substituteInPlace $out/lib/systemd/user/wepaper.service --replace-fail '%h/.local/bin/wepaper' "$out/bin/wepaper"
  '';

  # EGL, Vulkan (vulkan-loader) and libmpv are opened at run time, not linked;
  # ffmpeg, parec and fc-match are run when a wallpaper needs them.
  postFixup = ''
    wrapProgram $out/bin/wepaper \
      --prefix LD_LIBRARY_PATH : ${
        lib.makeLibraryPath [
          wayland
          libglvnd
          vulkan-loader
          mpv-unwrapped
        ]
      } \
      --prefix PATH : ${
        lib.makeBinPath [
          ffmpeg
          pulseaudio
          fontconfig
        ]
      }
    wrapProgram $out/bin/wepaper-web "''${gappsWrapperArgs[@]}"
  '';

  meta = {
    description = "Wallpaper Engine wallpapers as the Wayland desktop background";
    homepage = "https://github.com/MoonTiwzy/wepaper";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
    mainProgram = "wepaper";
  };
}
