# Browser backend

Linux targets native Wayland. Magpie uses [GPUI CE’s single-backend fix](https://github.com/gpui-ce/gpui-ce/pull/379) and enables only the Wayland backend in CE. Wry uses its `os-webview` feature without X11.

The [`BrowserSession` trait](../src/browser/mod.rs) defines the backend-independent API for one plugin profile. A production adapter still needs to enforce profile ownership, report capabilities and release the native view on close.

## Linux window ownership

Magpie keeps the application UI in GPUI CE. When a plugin needs user
interaction, such as sign-in or verification, the application opens a separate
GTK window hosting WebKitGTK through Wry. Revisit same-window embedding only
if an actual plugin requires it. Persistent profiles, header observation and
authentication can proceed independently of embedding. Running a WebView
without a visible window still needs native validation.

The [Linux probe](../probes/linux-webview/README.md) creates two top-level windows. CE owns the application window and drives GLib iterations from its foreground executor. A separate GTK window hosts Wry through [`build_gtk`](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/lib.rs#L2028-L2067). CE does not expose a GTK container for same-window composition.

Do not implement `BrowserSession::cookies` with Wry's synchronous Linux cookie helpers. Their 0.57.0 implementation drives `gtk::main_iteration()` until a channel reply arrives ([source](https://github.com/tauri-apps/wry/blob/wry-v0.57.0/src/webkitgtk/mod.rs#L1120-L1170)). The probe instead uses WebKitGTK's asynchronous `CookieManager::cookies(uri, ...)`, so a later adapter can honor `CookieUrlFiltering` without a nested UI loop or an unfiltered jar fallback.

## Remaining work

- Deliver asynchronous WebKitGTK results through the synchronous `BrowserSession` methods without blocking the UI thread.
- Validate plugin-specific profile directories, cookie persistence and request headers for subresources.
- Prove browser lifetime and shutdown in a production adapter. The probe only exercises local fixtures.
