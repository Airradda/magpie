# Grayjay Http package

`HttpPackage` adds the synchronous Grayjay `http` global to one `PluginRuntime`.
The host creates one package per plugin with explicit `HttpOptions`, then loads
the script with `PluginRuntime::load_with_packages`.

```rust
let package = HttpPackage::new(HttpOptions::new(["example.com"]))?;
let runtime = PluginRuntime::load_with_packages(
    "example",
    script,
    &config,
    &[&package],
)?;
```

The host supplies `allow_urls`, authenticated headers, and authenticated cookies.
The package never exposes stored credentials directly to JavaScript. It only
adds domain-matching credentials to requests made through the authenticated
client, selected by the `useAuth` argument or `http.newClient(true)`.

## Supported API

The ordinary `http` global supports these synchronous methods from Grayjay
revision `1c3cb176a6748204da1499d35fbda57032afe742`:

- `GET(url, headers, useAuth, useBytes)`
- `POST(url, body, headers, useAuth, useBytes)`
- `request(method, url, headers, useAuth, useBytes)`
- `requestWithBody(method, url, body, headers, useAuth, useBytes)`
- `newClient(useAuth)` and `getDefaultClient(useAuth)`
- Custom client `GET`, `POST`, `request`, `requestWithBody`,
  `setDefaultHeaders`, cookie policy setters, `resetAuthCookies`, and
  `clearOtherCookies`, and `setTimeout`.

Responses have Grayjay's `url`, `code`, `body`, `headers`, and `isOk` fields.
Headers are lower-case and preserve repeated values. String responses decode
the received bytes lossily as UTF-8. Byte responses are `Uint8Array` values.

Every initial URL and redirect destination must match `allowUrls`. Redirects
are followed manually so the check happens before a network request to the new
destination. A cross-origin redirect also removes request `Authorization`,
`Cookie`, and `Proxy-Authorization` values before the next request. Host-held
credentials are re-applied only if their domain matches that destination.

The package uses a dedicated current-thread Tokio worker around wreq. This
keeps the JavaScript API synchronous and avoids nesting a Tokio runtime when
the application has already entered one.

## Deliberately unsupported

`batch`, `socket`, and the optional `HttpImp` package are not installed.
`HttpImp` remains a separate transport-impersonation package. Browser-login
automation and browser-session authentication capture are also outside this
module. The host must supply already-captured credentials through
`HttpOptions.authentication`.

Cookie parsing covers ordinary name/value cookies and their `Domain` attribute.
It does not yet implement path, expiry, `SameSite`, or `Secure` attributes.
Host-only cookies stay host-only, which is stricter than Grayjay Android's
legacy root-domain fallback.

## Primary compatibility sources

- Grayjay [`PackageHttp.kt`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/engine/packages/PackageHttp.kt)
- Grayjay [`JSHttpClient.kt`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/api/media/platforms/js/internal/JSHttpClient.kt)
- Grayjay [`packageHttp.md`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/docs/packages/packageHttp.md)
- First-party YouTube fixture [`source.js`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/assets/scripts/source.js), which calls `http.POST(url, body, headers, false, true)` for a binary license response.
