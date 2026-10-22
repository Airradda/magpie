# GPUI CE stack decision

This is Magpie's selected UI, JavaScript, and browser direction. It replaces the earlier Longbridge GPUI Kit plan. The root Cargo workspace still contains that historical plan because the video-player port is a separate prerequisite. Do not use the root manifest as the target dependency graph.

## Selected versions

| Concern | Pin | Role |
| --- | --- | --- |
| UI API | [`gpui-ce` 0.2.2](https://github.com/gpui-ce/gpui-ce/tree/9a82fba4e5f1f9194a5489b7a417d164083dd67a) as Rust crate `gpui` | Magpie views, `App`, `Window`, and UI types |
| Platform constructor | `gpui_ce_platform` 0.1.0 at the same revision | `application()` chooses the operating-system platform |
| Linux platform and renderer | `gpui_ce_linux` 0.1.0, `gpui_ce_wgpu` 0.1.0, `gpui_ce_render` 0.1.0 | Linux windows and WGPU rendering |
| Text and CE support crates | `gpui_ce_parley` 0.1.0; `gpui_ce_collections`, `gpui_ce_refineable`, `gpui_ce_scheduler`, `gpui_ce_sum_tree` 0.2.2; `gpui_ce_util` 0.2.6; `gpui_ce_macros`, `gpui_ce_shared_string` 0.1.0 | Transitive UI types and rendering support |
| JavaScript host | [`rquickjs` 0.11.0](https://crates.io/crates/rquickjs/0.11.0) with `full` | One QuickJS runtime and context per plugin |
| Browser candidate | [`wry` 0.57.0](https://github.com/tauri-apps/wry/tree/wry-v0.57.0) | Separate browser adapter spike, not a CE element |

The source revision `9a82fba4e5f1f9194a5489b7a417d164083dd67a` is an inspected and build-probed CE revision. It is the probe's explicit pin, not evidence that a later application migration will be effortless. `gpui-ce` publishes the library name `gpui`; `gpui_ce_platform` is a separate package and exposes `application()`.

The locked probe resolves `wgpu` 29.0.4 and `raw-window-handle` 0.6.2. Its Wry path resolves `webkit2gtk` 2.0.2, `gtk`/`glib`/`gio` 0.18.2/0.18.5/0.18.4, `javascriptcore-rs` 1.1.2, and `soup3` 0.5.0. These are package versions, not a WebView runtime result.

## Package and type audit

CE's direct UI import is deliberately narrow:

```toml
gpui = { package = "gpui-ce", git = "https://github.com/gpui-ce/gpui-ce", rev = "9a82fba4e5f1f9194a5489b7a417d164083dd67a", version = "=0.2.2", default-features = false }
gpui_ce_platform = { git = "https://github.com/gpui-ce/gpui-ce", rev = "9a82fba4e5f1f9194a5489b7a417d164083dd67a", version = "=0.1.0", features = ["wayland", "x11"] }
```

`gpui_ce_platform` brings in `gpui_ce_linux`. That crate brings in `gpui_ce_wgpu`, `gpui_ce_render`, and `gpui_ce_parley`. The Linux build also resolves `gpui_ce_collections`, `gpui_ce_derive_refineable`, `gpui_ce_macros`, `gpui_ce_refineable`, `gpui_ce_scheduler`, `gpui_ce_shared_string`, `gpui_ce_sum_tree`, and `gpui_ce_util`. The lockfile also records CE's target-gated `gpui_ce_apple`, `gpui_ce_macos`, `gpui_ce_media`, `gpui_ce_web`, and `gpui_ce_windows`; Linux does not compile those packages. This is every UI-facing CE workspace package in the probe lockfile.

CE's upstream legacy and learning examples use the workspace dependency alias `gpui_platform`, whose package is `gpui_ce_platform`; they are not Magpie dependencies. The standalone probe replaces an upstream example for validation and imports its public types only from `gpui`: `App`, `Context`, `Render`, `Window`, `WindowOptions`, element helpers, and geometry helpers. It calls `gpui_ce_platform::application()` to obtain the native platform.

Do not pass a CE `Window`, `Entity`, `Context`, or element to JavaScript or browser code. Package names can be aliased in Cargo, but those types remain incompatible with Longbridge's `gpui-pre` and the video fork's upstream `gpui` 0.2 types.

| Old dependency | Audit result | Decision |
| --- | --- | --- |
| Longbridge `gpui-kit` 0.6.4 at `3c387ae0a3e9b14ee39fe98be2b51a882800aa16` | It uses `gpui-pre` 0.3.5 plus `gpui-base`, `gpui-component`, assets, platform, and web crates. | Replaced by direct CE. Do not retain or port GPUI Kit. |
| Longbridge `gpui-shell` at that revision | It depends on the same `gpui-pre` family and `quickjs-jit`. | Replaced by standalone `rquickjs` 0.11.0. Do not retain or port the shell. |
| Longbridge `gpui-wry` at that revision | It binds `lb-wry` 0.53.3 to `gpui-pre`. Its wrapper types cannot be used with CE. | Replaced by a browser adapter boundary. Do not port the wrapper. Wry 0.57.0 is the independently pinned adapter candidate. |
| Airradda `gpui-video-player` 0.1.2 at `62c8252867258d62fdd6bdd22e000a16029e0fd5` | It uses upstream `gpui` 0.2 and has a `gpui-component` development dependency. | Keep it out of the probe graph; port the fork to CE in its dedicated prerequisite task before migrating the application. |

The old root `Cargo.toml` and lockfile remain untouched on purpose. They are reference material until the video prerequisite has a separate reviewed change.

## QuickJS host handoff

`rquickjs` is a lower-level QuickJS binding, selected separately from any GPUI crate. It does not pull GPUI types into the plugin host and GPUI CE does not ship a JavaScript engine.

Create one `Runtime` and `Context` for each Grayjay plugin. Keep retained JavaScript objects and functions as `Persistent` values owned by that plugin record, then restore them only while entering the same context. Host callbacks should exchange serialized plugin-domain values or dedicated handles. They must not expose CE objects. Dispose every retained value, context, and runtime when the plugin unloads.

The probe test creates an object and a closure, saves both as `Persistent`, exits the host entry, and runs garbage collection before each of two later host entries. Each call restores both values and verifies object identity and accumulated state. It does not prove Grayjay package compatibility, host callbacks, module loading, cancellation, memory limits, or cross-context isolation. Those need runtime work.

## Browser adapter handoff

The selected strategy is a separate browser adapter that owns Wry, its GTK and GLib work, and every WebView object behind the planned `BrowserSession` interface. GPUI CE sends browser commands and receives browser-domain events. An embedded CE element is not yet proven. The first Linux spike may use an adapter-owned Wry window to investigate the backend, but must separately assess embedding in the CE application. It must not claim in-window CE composition until a real integration proves it.

CE's `Window` implements `HasWindowHandle` and `HasDisplayHandle` from `raw-window-handle` 0.6. Wry's generic child and window constructors use those handles only on X11. Its Wayland-capable path requires `WebViewBuilderExtUnix::build_gtk` with a GTK container. CE's Linux platform owns Wayland/X11 windows and does not publish a GTK container or a GLib event-loop hook. Wry also requires GTK initialization and GLib iterations alongside the host event loop. These are the missing integration pieces, not a type-alias problem.

At Wry 0.57.0, `WebContext::new(Some(plugin_data_dir))` and the WebView cookie methods provide a source-level route toward one persistent context and data directory per plugin. The navigation handler can observe navigation decisions. The wrapper does not establish the full Grayjay request-observation contract, including captured request headers and subresource traffic. A Linux spike must decide whether WebKitGTK resource hooks or a WebKit extension is needed. Cookie persistence, profiles, request observation, JavaScript execution, Wayland behavior, and UI-thread lifecycle remain unproven at runtime.

## Validation and native requirements

The checked artifact is [the nested probe](../probes/ce-stack). It has its own manifest and lockfile, so it does not resolve the old root graph.

Rust 1.98.1 is the only toolchain tested with the locked probe. The pinned [CE package manifest](https://github.com/gpui-ce/gpui-ce/blob/9a82fba4e5f1f9194a5489b7a417d164083dd67a/crates/gpui/Cargo.toml#L14) declares `rust-version = "1.95"`. The full probe dependency graph has not been validated on that version and has no verified minimum supported Rust version.

The development shell provided GTK3, GLib, WebKitGTK 4.1, X11, Wayland, `libxkbcommon`, fontconfig, EGL/Vulkan loader, and pkg-config. Wry's selected Linux package also expects WebKitGTK 4.1 and GTK3.

Run these from the repository root in Nushell. Clearing the two Nix compiler-flag variables inside the development shell avoids this environment's `collect2: Argument list too long` failure. A normal writable Cargo cache is fine; the temporary cache line is useful in restricted containers.

```nu
let cargo_home = ($env.TMPDIR? | default "/tmp" | path join "magpie-ce-cargo")
with-env {
  CARGO_HOME: $cargo_home
} {
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo build --manifest-path probes/ce-stack/Cargo.toml --locked
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo test --manifest-path probes/ce-stack/Cargo.toml --locked --test quickjs_retention
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo tree --manifest-path probes/ce-stack/Cargo.toml --locked -e normal -i gpui-ce
}
```

The locked executable build and the QuickJS retention test passed in this Nix shell. Formatting and the CE dependency-tree check also passed. The lockfile resolved and compiled Wry with the CE probe, but the executable does not invoke Wry. No graphical session was used, so there is no claim that a WebView opens, hardware playback works, or Grayjay plugins run.
