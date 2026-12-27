{
  description = "Magpie Linux development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, rust-overlay, flake-utils, ... }:
    flake-utils.lib.eachSystem [ "x86_64-linux" "aarch64-linux" ] (system:
      let
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs { inherit system overlays; };
        lib = pkgs.lib;

        rustToolchain = pkgs.rust-bin.stable.latest.default.override {
          extensions = [ "rust-src" "rust-analyzer" "rustfmt" "clippy" ];
        };

        gstreamerPackages = with pkgs.gst_all_1; [
          gstreamer
          gst-plugins-base
          gst-plugins-good
          gst-plugins-bad
          gst-libav
        ];

        linuxLibraries = with pkgs; [
          # GPUI CE and the separate Linux browser candidate
          alsa-lib
          dbus
          fontconfig
          freetype
          glib
          gtk3
          webkitgtk_4_1
          libxkbcommon
          wayland
          xkeyboard_config
          vulkan-loader

          # Media / hardware decode support
          libva
          pipewire

          # Native libraries used by application crates
          openssl
          sqlite
          zstd
        ];

        # wreq uses BoringSSL through btls. Its Linux build needs CMake, Perl,
        # pkg-config, and libclang in addition to the normal C/C++ toolchain.
        wreqBuildTools = with pkgs; [
          cmake
          perl
          llvmPackages.clang
          llvmPackages.libclang
        ];

        runtimeLibraries = gstreamerPackages ++ linuxLibraries;
        pkgConfigPackages = map lib.getDev runtimeLibraries;
        libclangPath = "${lib.getLib pkgs.llvmPackages.libclang}/lib";

        magpieApp = pkgs.writeShellApplication {
          name = "magpie";
          runtimeInputs = [
            rustToolchain
            pkgs.pkg-config
            pkgs.git
          ] ++ wreqBuildTools ++ runtimeLibraries;

          text = ''
            export GST_PLUGIN_SYSTEM_PATH_1_0="${lib.makeSearchPath "lib/gstreamer-1.0" gstreamerPackages}"
            export XKB_CONFIG_ROOT="${pkgs.xkeyboard_config}/share/X11/xkb"
            export LIBCLANG_PATH="${libclangPath}"
            export LD_LIBRARY_PATH="${lib.makeLibraryPath linuxLibraries}:''${LD_LIBRARY_PATH:-}"
            export PKG_CONFIG_PATH="${lib.makeSearchPath "lib/pkgconfig" pkgConfigPackages}:${lib.makeSearchPath "share/pkgconfig" pkgConfigPackages}:''${PKG_CONFIG_PATH:-}"

            exec cargo run -- "$@"
          '';
        };
      in rec {
        apps.default = {
          type = "app";
          program = "${magpieApp}/bin/magpie";
        };

        apps.magpie = {
          type = "app";
          program = "${magpieApp}/bin/magpie";
        };

        # Keep the CPU Vulkan and EGL drivers on the shell's glibc for smoke tests.
        devShells.software = devShells.default.overrideAttrs (_: {
          VK_DRIVER_FILES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.parsed.cpu.name}.json";
          __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
          LIBGL_DRIVERS_PATH = "${pkgs.mesa}/lib/dri";
          LIBGL_ALWAYS_SOFTWARE = "1";
          EGL_PLATFORM = "wayland";
        });

        devShells.default = pkgs.mkShell {
          packages = [
            rustToolchain
            pkgs.pkg-config
            pkgs.git
          ] ++ wreqBuildTools ++ runtimeLibraries;

          # Make GStreamer plugins discoverable inside the Nix shell.
          GST_PLUGIN_SYSTEM_PATH_1_0 = lib.makeSearchPath "lib/gstreamer-1.0" gstreamerPackages;

          # Avoid xkbcommon looking under /usr/share on NixOS.
          XKB_CONFIG_ROOT = "${pkgs.xkeyboard_config}/share/X11/xkb";

          # bindgen in the wreq/btls build must be able to find libclang.
          LIBCLANG_PATH = libclangPath;

          shellHook = ''
            export LD_LIBRARY_PATH="${lib.makeLibraryPath linuxLibraries}:''${LD_LIBRARY_PATH:-}"
          '';
        };
      });
}
