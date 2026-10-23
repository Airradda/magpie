# CE stack probe

This nested Cargo workspace keeps the selected GPUI CE, QuickJS, and browser-candidate dependency graph out of Magpie's current root workspace. It is an architecture probe, not the application migration.

Run it from the repository root with Nushell:

```nu
let cargo_home = ($env.TMPDIR? | default "/tmp" | path join "magpie-ce-cargo")
with-env {
  CARGO_HOME: $cargo_home
} {
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo build --manifest-path probes/ce-stack/Cargo.toml --locked
  nix develop --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo test --manifest-path probes/ce-stack/Cargo.toml --locked --test quickjs_retention
}
```

The first command compiles a minimal GPUI CE application that opens a CE platform window. The test proves that the selected QuickJS binding can retain an object and function across host calls in one context. The run command needs a graphical Linux session and is deliberately not a claim that the browser adapter, WebView, hardware video, or Grayjay plugins work.

`wry` is present to lock and resolve the candidate browser package. No Wry API appears in the probe code because it needs a separate adapter spike against a real CE window and event loop. See [the stack decision](../../docs/ce-stack.md) for the type and native-integration audit.
