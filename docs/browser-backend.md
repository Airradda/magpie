# Browser backend

Magpie's browser direction is separate from GPUI CE. The root pins `wry` 0.57.0 with its Linux `os-webview` and `x11` features. It is not the old Longbridge `gpui-wry` wrapper and does not make a WebView a CE element.

On Linux, Wry resolves GTK3, WebKitGTK 4.1, JavaScriptCore, and libsoup3 bindings. The Nix flake provides those native libraries. The nested CE stack probe checks that package graph, while the root application's locked check and test compile the direct Wry dependency. Neither check opens a WebView.

The [`BrowserSession` trait](../src/browser/mod.rs) defines the public API for a single plugin profile. It and the JavaScript host keep CE types private. The probe exercises native window handles independently of that trait. A production adapter still needs to enforce profile ownership, report capabilities, and release the native view on close.

`examples/linux_webview_probe.rs` is an opt-in, Linux-only source and runtime probe. On X11 or XWayland it converts CE's XCB handle to Wry's Xlib parent, owns one Wry child, dispatches pending GLib work from CE's foreground executor, resizes the child explicitly, uses local embedded fixtures for two navigations, and uses callback-based WebKitGTK JavaScript and URL-filtered cookie operations. It drops the Wry child before asking CE to quit, also releases it on a user-driven parent close, and follows parent bounds changes. The direct `gtk`, `webkit2gtk`, `soup3`, and `javascriptcore-rs` dependencies are target-gated to Linux.

This is deliberately not a Wayland embedding solution. [Wry 0.57.0 documents its raw-handle and child builders as X11-only on Linux](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/lib.rs#L1552-L1604), while its Wayland route requires [`WebViewBuilderExtUnix::build_gtk`](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/lib.rs#L2028-L2067) and a GTK container. CE's pinned `Window` publishes raw handles, including its Wayland handle, but no GTK container or GLib integration hook ([CE `Window`](https://github.com/gpui-ce/gpui-ce/blob/9a82fba4e5f1f9194a5489b7a417d164083dd67a/crates/gpui/src/window.rs#L7784-L7796)). The probe detects `RawWindowHandle::Wayland` and exits with that unsupported result before initializing GTK. It must not be described as a same-window Wayland WebView.

Do not implement `BrowserSession::cookies` with Wry's synchronous Linux cookie helpers. Their 0.57.0 implementation drives `gtk::main_iteration()` until a channel reply arrives ([source](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/webkitgtk/mod.rs#L1120-L1170)). The probe instead uses WebKitGTK's asynchronous `CookieManager::cookies(uri, ...)`, so a later adapter can honor `CookieUrlFiltering` without a nested UI loop or an unfiltered jar fallback.

The normal and development dependency audit has one compatible CE family. `zed-xim` is a transitive X11 input helper of `gpui_ce_linux`, not a retained Zed UI dependency. `zed-font-kit` is present only through target-gated `gpui_ce_macos` resolution and does not compile in the Linux graph.

## Validation record and remaining work

The probe type-checked on Linux through the repository Nix development shell with the exact root pins. Parent validation completed the locked executable build and root all-targets check. The final executable was run with both Wayland and X11 selection. Each reported its intended backend, then exited with status 1 because CE could not initialize a GPU context: Vulkan found no GPU adapters, and GL could not create a surface. Neither run reached WebKitGTK. Window lifetime, child rendering, navigation, JavaScript completion, cookies, resize, and native hooks therefore remain unverified. The active session provides Wayland and an X11 display; that does not remove the renderer failure or CE Wayland-container blocker.

The root explicitly enables both core CE display-selection markers as well as the platform backends. At the pinned revision the platform x11 feature enables gpui_linux/x11 but does not forward gpui/x11; without the latter, an X11-only run falls back to a headless window. The probe prints its selected backend so that fallback cannot count as an X11 result.

Still to prove:

- How the adapter will deliver asynchronous WebKitGTK results through the synchronous `BrowserSession` methods without blocking the UI thread.
- The X11/XWayland probe's runtime sequence: child creation and resize, both fixture navigations, asynchronous JavaScript completion, URL-filtered cookie callback, native WebKitGTK access, and explicit child teardown.
- Navigation, JavaScript evaluation, cookie persistence, profiles, and per-plugin data directories in a production adapter.
- Request and subresource observation. Wry's navigation callback does not establish Grayjay's `headersToFind` contract.
- Wayland behavior, GTK/GLib event-loop integration, and any path to CE composition.

Hardware-backed playback is outside this work. Nothing here proves a WebView, hardware decode, video rendering, or plugin compatibility. See [docs/ce-stack.md](ce-stack.md) for pins and probe evidence.
