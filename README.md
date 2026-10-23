# Magpie

Magpie is a GPUI re-implementation of Grayjay, aiming to have interoperability with its plugin system[^1] and database. The primary target system is Linux via Wayland, with X11, Mac, and Windows being second-class.

---

## Enter the development shell

```sh
nix develop
```

If you use direnv:

```sh
direnv allow
```

## Build

```sh
cargo build
```

## UI and JavaScript direction

Magpie's selected architecture uses GPUI Community Edition directly, a standalone QuickJS host, and a separate browser adapter. It does not port GPUI Kit, `gpui-shell`, or `gpui-wry`. The root manifest still records the earlier Longbridge plan while the video-player port prerequisite is pending. It is not the target UI graph.

The versioned CE stack, package and type audit, QuickJS lifecycle rules, browser boundary, and validation record are in [docs/ce-stack.md](docs/ce-stack.md). The nested [CE stack probe](probes/ce-stack) has its own manifest and lockfile so this decision can build without changing the root dependency graph.

## Browser/WebView dependencies

The browser backend will sit behind an adapter that owns Wry and its GTK/GLib lifecycle. Wry is not yet embedded in a CE window, and no WebView runtime capability is claimed. See [docs/browser-backend.md](docs/browser-backend.md) and [docs/ce-stack.md](docs/ce-stack.md).

## HTTP and GrayJay impersonation

Magpie uses `wreq` and `wreq-util` for plugin-facing HTTP. This lets the GrayJay compatibility layer reproduce browser TLS, HTTP/1, HTTP/2, header, and platform fingerprints when a plugin asks for the optional `HttpImp` package.

`wreq` builds BoringSSL through `btls`, so the flake includes CMake, Perl, Clang, libclang, and pkg-config. The `prefix-symbols` feature is enabled because the application may also link crates that use OpenSSL.

The current plugin behavior and planned GrayJay-to-wreq mappings are documented in [docs/network-emulation.md](docs/network-emulation.md).

## gpui-video-player development

The Airradda `gpui-video-player` fork is not part of the selected CE stack. It needs the planned CE port before Magpie migrates the root workspace. The historical pin remains only because this task does not alter the root graph.

## What the flake provides

- Current stable Rust, rust-analyzer, rustfmt, and clippy
- GPUI CE and browser-spike Linux native dependencies for X11 and Wayland
- Vulkan loader and libva
- GStreamer core, base, good, bad, and libav plugins
- SQLite, OpenSSL, and zstd
- pkg-config and Git
- CMake, Perl, Clang, and libclang for the wreq/BoringSSL build
- A normal Nix C/C++ toolchain for native Cargo dependencies

The Nix inputs are locked in `flake.lock`. Run `nix flake lock` when updating flake inputs and commit the resulting lockfile.

## Run through the flake

```sh
nix run .
```

The default flake app supplies the same native libraries and build tools as the development shell and runs `cargo run`. Arguments after `--` are forwarded to Magpie.

---

[^1]: Widevine support is not planned at this time due to its architectural complexities.
