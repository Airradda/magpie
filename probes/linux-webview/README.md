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
explicitly drop the Wry child before quitting GPUI. The parent close handler
releases that child first, and window-bounds changes resize it. The asynchronous
sequence has a twelve-second timeout. Exit status is 0 only for full success,
1 for failure or an interrupted sequence, and 2 for an unsupported native handle.

Run with the normal Wayland selection first. If CE creates a Wayland window,
the probe rejects its handle before GTK initialization. Renderer failure can
stop the probe before it reaches that check.

```nu
let worktree = (pwd)
let cargo_home = "/tmp/magpie-runtime-review-cargo"
with-env { CARGO_HOME: $cargo_home } {
  nix develop --option eval-cache false $worktree --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --manifest-path $"($worktree)/Cargo.toml" --example linux_webview_probe
}
```

For the X11/XWayland child path, remove `WAYLAND_DISPLAY` only for this probe so
CE picks the existing `DISPLAY` server, and set GTK to X11 for this process.
Do not use this as a Wayland test.

```nu
let worktree = (pwd)
let cargo_home = "/tmp/magpie-runtime-review-cargo"
with-env { CARGO_HOME: $cargo_home } {
  nix develop --option eval-cache false $worktree --command env -u WAYLAND_DISPLAY GDK_BACKEND=x11 NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo run --manifest-path $"($worktree)/Cargo.toml" --example linux_webview_probe
}
```

This is not an application browser backend. It captures the X11 private adapter
shape and is a runtime reproducer. It does not provide same-window Wayland
embedding, persistence, login handling, request/subresource headers, or a
public `BrowserSession` implementation.

Validation recorded in this branch: locked example build, locked root
all-targets check, formatting, and manifest-scope audit passed in the Nix shell.
The core `gpui` dependency explicitly enables `wayland` and `x11` so CE selects
the requested display backend. At this pin the platform crate's `x11` feature
does not forward the core selector marker; without it, the X11 run selected a
headless window instead.

Both graphical runs were attempted against the final executable. Normal
selection reported `Wayland`; removing `WAYLAND_DISPLAY` and selecting the existing
`DISPLAY=:0` reported `X11`. Both exited with status 1 before WebKitGTK:

```text
failed to initialize a GPU context for the window
Vulkan: No GPU adapters found
Gl: failed to create surface for any enabled backend
```

Neither run proved child creation, navigation, JavaScript, cookies, resize, or
shutdown behavior. Same-window Wayland embedding remains unsupported by this
probe independently of the renderer failure. This is a partial integration spike,
not completion of the Linux browser integration task.

The dependency refresh inherited from the Utilities merge passed the locked
example build and all 36 library tests. Rerunning the example on both display
paths reproduced the GPU initialization failure above. Both exited with status
1 before reaching WebKitGTK.
