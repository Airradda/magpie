# Browser backend

Magpie's browser direction is separate from GPUI CE. The root pins `wry` 0.57.0 with its Linux `os-webview` and `x11` features. It is not the old Longbridge `gpui-wry` wrapper and does not make a WebView a CE element.

On Linux, Wry resolves GTK3, WebKitGTK 4.1, JavaScriptCore, and libsoup3 bindings. The Nix flake provides those native libraries. The nested CE stack probe checks that package graph, while the root application's locked check and test compile the direct Wry dependency. Neither check opens a WebView.

`BrowserSession` is a future public browser-domain API. It and the JavaScript host must not expose CE `Window`, `Entity`, `Context`, or element types. A private native adapter may obtain `raw-window-handle` 0.6 window and display handles from CE for an X11 integration. That private bridge does not make Wry a CE element.

`examples/linux_webview_probe.rs` is an opt-in, Linux-only source and runtime probe. On X11 or XWayland it converts CE's XCB handle to Wry's Xlib parent, owns one Wry child, dispatches pending GLib work from CE's foreground executor, resizes the child explicitly, uses local embedded fixtures for two navigations, and uses callback-based WebKitGTK JavaScript and URL-filtered cookie operations. It drops the Wry child before asking CE to quit. The direct `gtk`, `webkit2gtk`, `soup3`, and `javascriptcore-rs` dependencies are target-gated to Linux.

This is deliberately not a Wayland embedding solution. [Wry 0.57.0 documents its raw-handle and child builders as X11-only on Linux](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/lib.rs#L1552-L1604), while its Wayland route requires [`WebViewBuilderExtUnix::build_gtk`](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/lib.rs#L2028-L2067) and a GTK container. CE's pinned `Window` publishes raw handles, including its Wayland handle, but no GTK container or GLib integration hook ([CE `Window`](https://github.com/gpui-ce/gpui-ce/blob/9a82fba4e5f1f9194a5489b7a417d164083dd67a/crates/gpui/src/window.rs#L7784-L7796)). The probe detects `RawWindowHandle::Wayland` and exits with that unsupported result before initializing GTK. It must not be described as a same-window Wayland WebView.

Do not implement `BrowserSession::cookies` with Wry's synchronous Linux cookie helpers. Their 0.57.0 implementation drives `gtk::main_iteration()` until a channel reply arrives ([source](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/webkitgtk/mod.rs#L1120-L1170)). The probe instead uses WebKitGTK's asynchronous `CookieManager::cookies(uri, ...)`, so a later adapter can honor `CookieUrlFiltering` without a nested UI loop or an unfiltered jar fallback.

The normal and development dependency audit has one compatible CE family. `zed-xim` is a transitive X11 input helper of `gpui_ce_linux`, not a retained Zed UI dependency. `zed-font-kit` is present only through target-gated `gpui_ce_macos` resolution and does not compile in the Linux graph.

## Validation record and remaining work

The probe type-checked on Linux through the repository Nix development shell with the exact root pins. A graphical runtime run has not completed in this environment: the bounded executable build was stopped before the binary linked, so there is no empirical claim for window lifetime, X11 child rendering, navigation, JavaScript completion, cookie callbacks, or native hooks. The active graphical session was Wayland with an X11 display available; that does not remove the CE Wayland-container blocker.

Still to prove:

- `BrowserSession` ownership and UI-thread lifecycle.
- The X11/XWayland probe's runtime sequence: child creation and resize, both fixture navigations, asynchronous JavaScript completion, URL-filtered cookie callback, native WebKitGTK access, and explicit child teardown.
- Navigation, JavaScript evaluation, cookie persistence, profiles, and per-plugin data directories in a production adapter.
- Request and subresource observation. Wry's navigation callback does not establish Grayjay's `headersToFind` contract.
- Wayland behavior, GTK/GLib event-loop integration, and any path to CE composition.

Hardware-backed playback is outside this work. Nothing here proves a WebView, hardware decode, video rendering, or plugin compatibility. See [docs/ce-stack.md](ce-stack.md) for pins and probe evidence.
