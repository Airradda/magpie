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

Magpie uses GPUI Community Edition directly. The UI crates are `gpui-ce` 0.2.2, imported as `gpui`, and `gpui_ce_platform` 0.1.0, both pinned to revision `9a82fba4e5f1f9194a5489b7a417d164083dd67a`. Linux Wayland is the primary platform and the platform crate keeps X11 enabled. `src/main.rs` contains a small CE window entry point, so the root application compiles against that stack.

Magpie pins standalone `rquickjs` 0.11.0 with its `full` feature for later plugin-host work. That work must not expose GPUI objects. Magpie has no `gpui-kit`, `gpui-shell`, or Longbridge QuickJS compatibility patch.

## Browser/WebView dependencies

The browser candidate is standalone `wry` 0.57.0. A later adapter owns Wry and exposes a browser-domain boundary to GPUI CE. It is not a GPUI element, and the current selection does not prove embedding, cookies, request observation, JavaScript evaluation, or an event-loop integration. On Linux, the development flake provides WebKitGTK 4.1 alongside GTK3, GLib, X11, and Wayland. See [docs/browser-backend.md](docs/browser-backend.md) and [docs/ce-stack.md](docs/ce-stack.md).

The nested [CE stack probe](probes/ce-stack) retains independent build, package-resolution, and QuickJS-retention evidence. It is not a substitute for the root application's locked check and test.

## HTTP and GrayJay impersonation

Magpie uses `wreq` and `wreq-util` for plugin-facing HTTP. This lets the GrayJay compatibility layer reproduce browser TLS, HTTP/1, HTTP/2, header, and platform fingerprints when a plugin asks for the optional `HttpImp` package.

`wreq` builds BoringSSL through `btls`, so the flake includes CMake, Perl, Clang, libclang, and pkg-config. The `prefix-symbols` feature is enabled because the application may also link crates that use OpenSSL.

The current plugin behavior and planned GrayJay-to-wreq mappings are documented in [docs/network-emulation.md](docs/network-emulation.md).

## gpui-video-player development

Magpie pins the Airradda fork to published CE-port commit `d7b93788633994573116703dc9c1d1064b35bc56`. The player uses the same CE revision as Magpie and no local path. Hardware decoding, color conversion, and playback runtime work remain separate.

## What the flake provides

- Current stable Rust, rust-analyzer, rustfmt, and clippy
- GPUI CE and browser-spike Linux native dependencies for Wayland and X11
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
