# Grayjay utilities

Magpie injects a per-plugin `utility` object before it evaluates the plugin script when its configuration lists `Utilities` in `packages` or `packagesOptional`. That matches Grayjay's package selection at commit [`1c3cb176a6748204da1499d35fbda57032afe742`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/engine/packages/PackageUtilities.kt), whose `PackageUtilities` class names these seven methods:

| Method | Input | Result |
| --- | --- | --- |
| `utility.toBase64(bytes)` | `Array` of byte values or `Uint8Array` | Standard Base64 without padding |
| `utility.fromBase64(text)` | Padded or unpadded standard Base64, ignoring ASCII whitespace | `Uint8Array` |
| `utility.md5(bytes)` | byte array | `Uint8Array` digest |
| `utility.md5String(text)` | UTF-8 string | lower-case hex digest |
| `utility.sha256(bytes)` | byte array | `Uint8Array` digest |
| `utility.sha256String(text)` | UTF-8 string | lower-case hex digest |
| `utility.randomUUID()` | none | RFC 4122 version-4 UUID |

The pinned YouTube fixture at [`c7fff1054fbce40e0bd795b351369127ec2f3e07`](https://github.com/futo-org/grayjay-plugin-youtube/blob/c7fff1054fbce40e0bd795b351369127ec2f3e07/YoutubeScript.js#L3040-L3078) calls `utility.toBase64(array)` to make a request filter and calls `bridge.log(...)` directly. The test fixture covers that array call, typed bytes, Unicode UTF-8 bytes, known hashes, malformed Base64, UUID form and uniqueness, plus a scoped log sink.

Grayjay's pinned [`source.js`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/assets/scripts/source.js#L889-L1080) also supplies JavaScript-only `URLSearchParams`, `encodePathSegment`, `btoa`, `atob`, and `log`. Magpie supplies compatible narrow versions of those helpers. They use only JavaScript string and byte operations plus `bridge.log`; they do not grant URL fetching or file access. A later full `source.js` prelude may replace them. The helper tests cover padded and unpadded Latin-1 Base64, repeated query keys and reserved object-property names. Unlike the pinned prelude, query storage uses a null-prototype map and copying preserves key/value order; this deliberately avoids its prototype-key and swapped-copy defects. Duplicate key iteration follows the pinned helper behavior. These are narrow compatibility helpers, not a complete WHATWG URL implementation.

`bridge.log` and the fallback `console.log` call a plugin-scoped `PluginLogSink`. `PluginRuntime::load` and `load_with_handle_policy` discard those messages by default. Use `load_with_log_sink` or `load_with_handle_policy_and_log_sink` only with a sink that redacts and protects plugin-originated data. This avoids putting authentication values from plugin logs into application diagnostics by default.

This does not claim full provider compatibility. In particular, it does not implement Grayjay HTTP packages, Browser/JSDOM, authentication properties, `bridge` timers or device metadata, package loading, Web Crypto, URL construction/parsing, filesystem access, or broad QuickJS standard-library access.
