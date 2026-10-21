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

## GPUI CE and JavaScript

Magpie is moving to GPUI Community Edition directly. The target UI crates are `gpui-ce` 0.2.2, imported as `gpui`, and `gpui_ce_platform` 0.1.0, both pinned to revision `9a82fba4e5f1f9194a5489b7a417d164083dd67a`. Linux Wayland is the primary platform and the platform crate keeps X11 enabled.

The JavaScript host is standalone `rquickjs` 0.11.0 with its `full` feature. It does not receive GPUI objects. The old Longbridge GPUI Kit manifest entries are temporary while the Airradda video-player fork is ported to the same CE family. [The migration handoff](docs/ce-migration-handoff.md) records the atomic manifest and lockfile change that follows that port.

## Browser/WebView dependencies

The browser candidate is standalone `wry` 0.57.0. A later adapter owns Wry and exposes a browser-domain boundary to GPUI CE. It is not a GPUI element, and the current selection does not prove embedding, cookies, request observation, JavaScript evaluation, or an event-loop integration. On Linux, the development flake provides WebKitGTK 4.1 alongside GTK3, GLib, X11, and Wayland. See [docs/browser-backend.md](docs/browser-backend.md).

## HTTP and GrayJay impersonation

Magpie uses `wreq` and `wreq-util` for plugin-facing HTTP. This lets the GrayJay compatibility layer reproduce browser TLS, HTTP/1, HTTP/2, header, and platform fingerprints when a plugin asks for the optional `HttpImp` package.

`wreq` builds BoringSSL through `btls`, so the flake includes CMake, Perl, Clang, libclang, and pkg-config. The `prefix-symbols` feature is enabled because the application may also link crates that use OpenSSL.

The current plugin behavior and planned GrayJay-to-wreq mappings are documented in [docs/network-emulation.md](docs/network-emulation.md).

## gpui-video-player development

The Airradda `gpui-video-player` fork must be pinned to its reviewed CE port commit before the root application moves to CE. The migration does not use a local path or a substitute player revision. Hardware decoding, color conversion, and playback runtime work remain separate.

## What the flake provides

- Current stable Rust, rust-analyzer, rustfmt, and clippy
- GPUI CE Linux native dependencies for Wayland and X11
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
