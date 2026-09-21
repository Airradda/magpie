# Browser backend

Magpie's selected Linux browser stack is pinned to the GPUI Kit revision used by the application UI and JavaScript host:

| Layer | Selection |
| --- | --- |
| GPUI integration | `gpui-wry` 0.6.4 from Longbridge's `gpui-kit` revision `3c387ae0a3e9b14ee39fe98be2b51a882800aa16` |
| Native WebView backend | `lb-wry` 0.53.3, selected by `gpui-wry` |
| Linux toolkit | GTK3 and GLib |
| Linux WebView engine | WebKitGTK 4.1 (`webkit2gtk-4.1`, JavaScriptCore 4.1, libsoup 3) |
| GPUI family | `gpui-pre` 0.3.5 and its aligned platform crates |

The dependency and native-library selection is reproducible through `Cargo.lock` and `flake.nix`. WebKitGTK 4.0 is not used; current nixpkgs removes it in favor of the 4.1 stack.

The lockfile deliberately keeps the aligned GPUI family at 0.3.5. A plain `cargo generate-lockfile` may float the compatible-looking `^0.3.5` requirements to 0.3.6, whose API is not compatible with this GPUI Kit revision. Preserve the 0.3.5 family when updating dependencies until the GPUI Kit pin moves.

## What the selected crates provide

The pinned `gpui-wry` crate wraps a native Wry WebView as a GPUI element. Its API provides:

- WebView layout, visibility, focus, and lifetime management inside a GPUI window.
- URL navigation and JavaScript evaluation through the underlying Wry WebView.
- An owned raw Wry handle for capabilities that are not part of the GPUI wrapper.

The dependency is compiled and linked successfully inside Magpie's Nix development shell. This validates the package and native-library selection, not a running WebView session.

## Deliberate follow-up work

The selected stack does not by itself complete the Grayjay browser contract. The following remain in the browser tasks:

- Define `BrowserSession` around the UI-thread-local WebView lifecycle.
- Prove event-loop integration, navigation, JavaScript execution, cookies, and profile persistence on Linux.
- Determine whether request observation and `headersToFind` require native WebKitGTK hooks beyond Wry's portable API.
- Keep credentials and retained browser objects isolated per plugin.

The native integration spike should record which of these capabilities are available on Linux before the abstraction is treated as cross-platform.
