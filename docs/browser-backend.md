# Browser backend

Magpie will use a browser adapter separate from GPUI CE. The selected package-resolution pin is `wry` 0.57.0. It is not the old Longbridge `gpui-wry` wrapper, and it is not yet a running embedded WebView.

On Linux, Wry 0.57.0 resolves GTK3 bindings, WebKitGTK 4.1 bindings, JavaScriptCore bindings, and libsoup3 bindings. The development flake provides GTK3, GLib, WebKitGTK 4.1, X11, and Wayland, and the CE stack probe checks that dependency graph in the Nix shell. This verifies package resolution and compilation checks, not WebView runtime behavior.

CE `Window` provides `raw-window-handle` 0.6 window and display handles. Wry's generic path supports those handles on X11. Its Wayland-capable path needs a GTK container and a live GLib event loop. CE does not publish either, so the first adapter spike owns Wry's GTK/GLib lifecycle and window instead of trying to wrap Wry in a CE element.

The adapter must keep a separate Wry `WebContext` and data directory for every plugin, and it must retain the context for the lifetime of its WebViews. Wry exposes cookie and navigation APIs in source, but Magpie has not exercised cookie persistence, profiles, JavaScript execution, request/response observation, or Wayland behavior. In particular, Wry's navigation callback does not prove Grayjay's `headersToFind` or subresource-observation requirements. Test WebKitGTK hooks or a WebKit extension before committing to that contract.

Hardware-backed playback is outside this adapter probe. No statement here proves a WebView, hardware decode, video rendering, or plugin compatibility.

See [docs/ce-stack.md](ce-stack.md) for versions, validation commands, and the CE window-handle audit.
