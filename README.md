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

## GPUI Kit and JavaScript

Magpie uses `gpui-kit` and `gpui-shell` from the same pinned Git revision of Longbridge's GPUI Kit workspace. `gpui-shell` is the JavaScript host; its default feature uses QuickJS through the `quickjs-jit` family. The root Cargo workspace patches `rquickjs` to the compatibility facade used by that runtime. Magpie does not depend directly on `deno_core` or `rusty_v8`.

The dependency must remain on the GPUI Kit Git workspace: the crates.io package with the name `gpui-shell` is a separate binary and is not the runtime library.

## Browser/WebView dependencies

Magpie pins `gpui-wry` to the same GPUI Kit revision as `gpui-kit` and `gpui-shell`. On Linux, the development flake provides WebKitGTK 4.1 alongside GTK3, GLib, X11, and Wayland. See [docs/browser-backend.md](docs/browser-backend.md) for the selected stack and its capability boundary.

## HTTP and GrayJay impersonation

Magpie uses `wreq` and `wreq-util` for plugin-facing HTTP. This lets the GrayJay compatibility layer reproduce browser TLS, HTTP/1, HTTP/2, header, and platform fingerprints when a plugin asks for the optional `HttpImp` package.

`wreq` builds BoringSSL through `btls`, so the flake includes CMake, Perl, Clang, libclang, and pkg-config. The `prefix-symbols` feature is enabled because the application may also link crates that use OpenSSL.

The current plugin behavior and planned GrayJay-to-wreq mappings are documented in [docs/network-emulation.md](docs/network-emulation.md).

## gpui-video-player development

Magpie uses the Airradda `gpui-video-player` fork pinned to a Git revision in `Cargo.toml`. Update that revision deliberately when syncing player changes or switch to a local checkout while developing the fork. Keep it explicit while the hardware-decoding and metadata-aware SDR presentation work is developed.

## What the flake provides

- Current stable Rust, rust-analyzer, rustfmt, and clippy
- GPUI Kit Linux native dependencies for X11 and Wayland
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
