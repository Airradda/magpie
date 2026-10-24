# Linux WebView probe

`examples/linux_webview_probe.rs` is an opt-in runtime probe for the private
Linux CE-to-Wry adapter boundary. On the X11 path it attempts to create one
GPUI CE window, convert its XCB handle to the Xlib handle required by Wry
0.57.0, embed a WebKitGTK child, and drive pending GTK work from the GPUI
foreground executor.

The two HTML files in `fixtures/` are embedded through Wry's local custom
protocol. The probe is intended to visit both pages, evaluate JavaScript through
WebKitGTK's asynchronous callback API, write a nonsecret native cookie, query
that cookie for one URL through WebKitGTK's asynchronous cookie API, then
explicitly drop the Wry child before quitting GPUI. It has a twelve-second
timeout.

Run the Wayland rejection check first. When CE selects a Wayland window, the
probe rejects it before GTK initialization and does not open a browser.

```nu
let worktree = (pwd)
let cargo_home = "/tmp/magpie-runtime-review-cargo"
with-env { CARGO_HOME: $cargo_home } {
  nix develop --option eval-cache false $worktree --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --manifest-path $"($worktree)/Cargo.toml" --example linux_webview_probe
}
```

For the X11/XWayland child path, remove `WAYLAND_DISPLAY` only for this probe so
CE picks the existing `DISPLAY` server. Do not use this as a Wayland test.

```nu
let worktree = (pwd)
let cargo_home = "/tmp/magpie-runtime-review-cargo"
with-env { CARGO_HOME: $cargo_home } {
  nix develop --option eval-cache false $worktree --command env WAYLAND_DISPLAY= NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --manifest-path $"($worktree)/Cargo.toml" --example linux_webview_probe
}
```

This is not an application browser backend. It captures the X11 private adapter
shape and is a runtime reproducer. It does not provide same-window Wayland
embedding, persistence, login handling, request/subresource headers, or a
public `BrowserSession` implementation.

Validation recorded in this branch: the example type-checks in the repository's
Nix shell. The graphical sequence has not run to completion in this environment,
so this file makes no runtime-success claim.
