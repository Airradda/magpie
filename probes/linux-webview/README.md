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

The default run checks a single temporary profile.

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

## Profile persistence and isolation

Run the four-process check from a Wayland session with

```nu
nix develop .#software --command env GTK_CSD=1 NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --locked --example linux_webview_probe -- --verify-profiles
```

The parent owns one temporary directory and launches a fresh process for
each phase. Alpha and beta use the same fixture origin, storage key, cookie
name and cookie URL. Each must start empty and then recover its own marker
when reopened after the other profile has written. Each child checks the
previous values before replacing them and runs the full viewport and cookie
filter checks. The parent removes the profiles on normal exit.

All four phases passed on software Wayland with client-side decorations.
This covers sequential launches with synthetic data. Concurrent sessions,
provider login, request observation and production adapter behavior remain
untested.

## Request header observation

```nu
nix develop .#software --command env GTK_CSD=1 NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --locked --example linux_webview_probe -- --verify-headers
```

This opt-in mode serves the second page on an ephemeral IPv4 loopback port.
The page issues a same-origin XMLHttpRequest with synthetic headers and marks
itself ready only after receiving the expected response. WebKitGTK's
`resource-load-started` signal must expose the request through
`URIRequest::http_headers`. The observer checks the actual request origin, selects
Authorization globally and X-Probe for 127.0.0.1, and verifies that a third
header present on the request is excluded because it belongs to another host.
The loopback server independently requires the excluded header. The probe
records only result flags and fails if a disconnected observer fires.

The custom protocol alone did not expose the expected headers in this test.
Wry navigation callbacks alone cannot verify a subresource request. This
Linux probe does not enable production capture or establish coverage for
redirects, browser-added credentials, other platforms or real provider login.

A second active observer drops itself during its first matching callback.
It must receive exactly one field from the two-field request, while the
long-lived observer still receives both. This checks cancellation during
WebKit's current header iteration as well as disconnection before navigation.

The header probe also prepares a synthetic login plan and applies its
user-agent override when building Wry. The loopback server requires the
override on both the HTML and XMLHttpRequest requests. The fixture checks
`navigator.userAgent` independently. The synthetic HTTPS login URL is
never loaded. This verifies native configuration without a provider login.
