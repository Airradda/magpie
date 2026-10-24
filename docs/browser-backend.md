# Browser backend

Magpie's browser direction is separate from GPUI CE. The root pins `wry` 0.57.0 with its Linux `os-webview` and `x11` features. It is not the old Longbridge `gpui-wry` wrapper and does not provide a running embedded WebView.

On Linux, Wry resolves GTK3, WebKitGTK 4.1, JavaScriptCore, and libsoup3 bindings. The Nix flake provides those native libraries. The nested CE stack probe checks that package graph, while the root application's locked check and test compile the direct Wry dependency. Neither check opens a WebView.

`BrowserSession` is a future public browser-domain API. It and the JavaScript host must not expose CE `Window`, `Entity`, `Context`, or element types. A private native adapter may obtain `raw-window-handle` 0.6 window and display handles from CE for an X11 integration. That private bridge does not make Wry a CE element.

Wry's Wayland path needs a GTK container through `WebViewBuilderExtUnix::build_gtk` and a live GLib event loop. CE does not publish either. The first adapter spike may own an adapter window and the GTK/GLib lifecycle, but Wayland integration and in-window composition remain unproven.

The normal and development dependency audit has one compatible CE family. `zed-xim` is a transitive X11 input helper of `gpui_ce_linux`, not a retained Zed UI dependency. `zed-font-kit` is present only through target-gated `gpui_ce_macos` resolution and does not compile in the Linux graph.

## Still to prove

- `BrowserSession` ownership and UI-thread lifecycle.
- Navigation, JavaScript evaluation, cookie persistence, profiles, and per-plugin data directories.
- Request and subresource observation. Wry's navigation callback does not establish Grayjay's `headersToFind` contract.
- Wayland behavior, GTK/GLib event-loop integration, and any path to CE composition.

Hardware-backed playback is outside this work. Nothing here proves a WebView, hardware decode, video rendering, or plugin compatibility. See [docs/ce-stack.md](ce-stack.md) for pins and probe evidence.
