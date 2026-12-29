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

## Viewport validation

After the second navigation the probe checks the JavaScript viewport against
the GTK allocation, then adds 48 logical pixels of end margin and 32 of bottom
margin to the WebView. It waits for both GTK and WebKit to reflect the change
before starting the cookie checks. It measures the GTK content box inside the window each
time because a Wayland compositor can retile the window during startup.
The box excludes client-side titlebars and borders. The comparison accounts
for device pixel ratio and GTK scale. Set `GTK_CSD=1` for a decorated test run.

On the software Wayland run, GDK initially reported an unset resolution
of -1 and WebKit reported negative viewport sizes. The probe supplies 96 DPI
only when GDK reports a nonpositive resolution. This affects the probe
process only. With that fallback a run measured 480×987 followed by 432×955
logical pixels and passed both cookie assertions. The test covers child
allocation in the standalone GTK host. CE and GTK remain separate windows.
