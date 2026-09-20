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

Magpie uses GPUI Kit as the application UI layer. The crates.io `gpui-shell` 0.1.0 package is a binary-only Hello World example, not a library that Magpie can link.

The Grayjay QuickJS host is a separate Magpie implementation task. Magpie does not depend directly on `deno_core` or `rusty_v8`, and no QuickJS library is pinned until that host is implemented.

## HTTP and GrayJay impersonation

Magpie uses `wreq` and `wreq-util` for plugin-facing HTTP. This lets the GrayJay compatibility layer reproduce browser TLS, HTTP/1, HTTP/2, header, and platform fingerprints when a plugin asks for the optional `HttpImp` package.

`wreq` builds BoringSSL through `btls`, so the flake includes CMake, Perl, Clang, libclang, and pkg-config. The `prefix-symbols` feature is enabled because the application may also link crates that use OpenSSL.

The current plugin behavior and planned GrayJay-to-wreq mappings are documented in [docs/network-emulation.md](docs/network-emulation.md).

## gpui-video-player development

The initial `Cargo.toml` still names the crates.io release. Magpie already expects to modify the player, including updating it to the GPUI version pinned by GPUI Kit. When that work starts, switch the dependency to the local checkout or fork, for example:

```toml
gpui-video-player = { path = "vendor/gpui-video-player" }
```

or pin the Magpie fork to a Git revision.

## What the flake provides

- Current stable Rust, rust-analyzer, rustfmt, and clippy
- GPUI Kit Linux native dependencies for X11 and Wayland
- Vulkan loader and libva
- GStreamer core, base, good, bad, and libav plugins
- SQLite, OpenSSL, and zstd
- pkg-config and Git
- CMake, Perl, Clang, and libclang for the wreq/BoringSSL build
- A normal Nix C/C++ toolchain for native Cargo dependencies

A `flake.lock` is intentionally not included in this bootstrap. Run `nix flake lock` once in the real repository and commit it there.

## Run through the flake

```sh
nix run .
```

The default flake app supplies the same native libraries and build tools as the development shell and runs `cargo run`. Arguments after `--` are forwarded to Magpie.

---

[^1]: Widevine support is not planned at this time due to its architectural complexities.
