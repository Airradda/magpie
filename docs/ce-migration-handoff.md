# GPUI CE migration handoff

The root manifest is deliberately still on the old Longbridge graph. The CE video-player port is a hard dependency: a root lockfile that mixes its upstream GPUI types with GPUI CE is invalid for the application. Do not replace the root graph until the port task provides its reviewed commit SHA.

When that SHA arrives, make this one atomic change.

```toml
[dependencies]
# `gpui-ce` exposes the Rust library name `gpui`.
gpui = { package = "gpui-ce", git = "https://github.com/gpui-ce/gpui-ce", rev = "9a82fba4e5f1f9194a5489b7a417d164083dd67a", version = "=0.2.2", default-features = false }
gpui_ce_platform = { git = "https://github.com/gpui-ce/gpui-ce", rev = "9a82fba4e5f1f9194a5489b7a417d164083dd67a", version = "=0.1.0", features = ["wayland", "x11"] }
rquickjs = { version = "=0.11.0", features = ["full"] }
wry = { version = "=0.57.0", default-features = false, features = ["os-webview", "x11"] }
gpui-video-player = { git = "https://github.com/Airradda/gpui-video-player", rev = "<reviewed CE port SHA>", version = "=0.1.2" }
```

Remove `gpui-kit`, `gpui-shell`, `gpui-wry`, and the Longbridge `rquickjs` patch in the same edit. The player revision must be a real reachable commit from the port task, never a local path, placeholder, or guessed SHA.

`src/main.rs` is still empty. Copy the minimal CE entry point from the reviewed selection handoff, then give it Magpie's application identifier. That entry point calls `gpui_ce_platform::application()`, opens a CE `Window`, and compiles with Wayland and X11 enabled. It does not start QuickJS, Wry, plugins, or playback.

Run the migration checks in the Nix shell after generating and reviewing `Cargo.lock`. These are Nushell commands.

```nu
let cargo_home = ($env.TMPDIR? | default "/tmp" | path join "magpie-ce-cargo")
with-env { CARGO_HOME: $cargo_home } {
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo check --locked
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo test --locked
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo tree --locked -e normal -i gpui-ce
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo tree --locked -e normal -i gpui-video-player
}
```

Audit the normal and development dependency trees before accepting the lockfile. The expected CE support packages are `gpui_ce_collections`, `gpui_ce_refineable`, `gpui_ce_scheduler`, `gpui_ce_sum_tree`, and `gpui_ce_util`, plus CE's platform, renderer, and text crates. They are CE workspace utilities, not the older Zed crates with similar generic names. The final graph must not contain `gpui-pre`, `gpui-kit`, `gpui-shell`, `gpui-wry`, `lb-wry`, or `quickjs-jit`.

The selection probe compiled with Rust 1.98.1. It did not validate a lower Rust version. It also did not run a graphical application, a WebView, a Grayjay plugin, or hardware playback.
