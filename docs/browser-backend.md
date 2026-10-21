# Browser backend

Magpie's browser direction is independent from GPUI CE. The selected candidate is `wry` 0.57.0 with its Linux `os-webview` and `x11` features. It uses GTK3, GLib, and WebKitGTK 4.1 on Linux. The Nix flake supplies those native libraries.

The browser adapter owns every Wry and WebView object. GPUI CE sends browser commands to that adapter and receives browser-domain events. Do not pass a CE `Window`, `Entity`, `Context`, or element into the adapter.

`gpui-wry`, `lb-wry`, and the Longbridge `gpui-pre` family are not part of the target graph. They bind to incompatible GPUI types and must leave with the old GPUI Kit dependencies.

## What the build proves

The root application resolves and compiles the pinned package versions. That confirms the native package selection and the separate Wry dependency build. It does not show a WebView window or embedded CE content.

The normal and development dependency audit has one compatible CE family. `zed-xim` is a transitive X11 input helper of `gpui_ce_linux`, not a retained Zed UI dependency. `zed-font-kit` is present only through target-gated `gpui_ce_macos` resolution and does not compile in the Linux graph. These package names do not indicate that Magpie kept the older GPUI stack.

Wry can use raw window handles for X11. Its Wayland route uses a GTK container through `WebViewBuilderExtUnix::build_gtk`. GPUI CE owns its Linux windows and does not expose a GTK container or a GLib event-loop hook. An adapter-owned Wry window may be useful for the first Linux spike, but it does not prove in-window composition.

## Still to prove

- `BrowserSession` ownership, UI-thread lifecycle, and event-loop integration.
- Navigation, JavaScript evaluation, cookie persistence, and a per-plugin data directory.
- Request observation, including headers and subresources. Wry's navigation handler alone does not establish that contract.
- Wayland behavior and any path to CE composition.

The later browser spike must report observed runtime behavior before Magpie treats these capabilities as available.
