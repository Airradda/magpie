# Native Wayland WebView probe

From the repository root in a Wayland session, run

```nu
nix develop --option eval-cache false . --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --locked --example linux_webview_probe
```

For a software Vulkan and EGL run on a Wayland desktop, use the Mesa drivers from the same Nixpkgs revision as Magpie. This leaves the default shell's graphics selection intact.

```nu
nix develop .#software --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --locked --example linux_webview_probe
```

The software run completed both local navigations, verified each fixture and the value 42 through JavaScript, and confirmed that the root URL returned the test cookie while excluding a cookie restricted to `/private`. With only DISPLAY set, the probe exited with status 2.

CE opens the application window and drives GTK on its foreground executor. Wry uses a separate GTK top-level window. Closing either window early fails the probe. The two windows have independent sizes.

The two HTML files in `fixtures/` are embedded through Wry's local custom
protocol. The probe is intended to visit both pages, validate each page through
WebKitGTK's asynchronous callback API, write a nonsecret native cookie, query
that cookie for one URL through WebKitGTK's asynchronous cookie API, then
explicitly drop the WebView before quitting GPUI. The callback sequence has a twelve-second timeout. Exit status 0 means all stages completed, 1 indicates failure or interruption, and 2 means the required Wayland backend is unavailable.

A successful run does not demonstrate same-window composition, login, persistent profiles, request observation or hardware video playback.
