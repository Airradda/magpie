# Grayjay Http package

`HttpPackage` adds the synchronous Grayjay `http` global to one `PluginRuntime`.
The host grants HTTP access with explicit `HttpOptions`, then loads the script
with `PluginRuntime::load_with_packages`. Loading without that package installs
no `http` global. Each installation starts a private worker and cookie/client
state. Reusing a package configuration across runtimes does not share mutable
state. Worker startup errors fail plugin loading.

Bind each HTTP package to a nonblank, host-assigned plugin ID. The host must
associate the correct credentials and permissions with that ID. The runtime
rejects a mismatched ID before running the script, even if the script config
claims the package owner’s ID. Native WebView isolation is a separate concern.

```rust
let package = HttpPackage::new("example", HttpOptions::new(["example.com"]))?;
let runtime = PluginRuntime::load_with_packages(
    "example",
    script,
    &config,
    &[&package],
)?;
```

The host supplies `allow_urls`, authenticated headers, and authenticated cookies.
The package never exposes stored credentials directly to JavaScript. It only
adds domain-matching credentials to HTTPS requests made through the authenticated
client, selected by the `useAuth` argument or `http.newClient(true)`. This rule
applies to the initial request and every redirect hop. Ordinary response cookies
follow the cookie jar's scope and Secure rules.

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
Headers are lower-case and preserve repeated values. By default, JavaScript sees
only Grayjay's response-header allowlist: `content-type`, `date`,
`content-length`, `last-modified`, `etag`, `cache-control`,
`content-encoding`, `content-disposition`, and `connection`. The host can set
`allow_all_response_headers` to expose other headers on unauthenticated
requests. Requests through an authenticated client still use the allowlist
whenever the host supplied authentication material. Native cookie handling uses
raw response headers internally, including hidden `Set-Cookie` values.

String responses use the declared Content-Type charset with BOM detection and
UTF-8 as the fallback. Invalid byte sequences use replacement characters. Byte
responses are `Uint8Array` values. HTTP error status codes return response
objects with `isOk: false`; transport and policy failures throw JavaScript
errors.

Every initial URL and redirect destination must match the host-supplied
`allow_urls`, corresponding to Grayjay `allowUrls`. Patterns are exact host
names or leading-dot suffixes. `.example.com` allows that host and its
subdomains. An empty list denies all requests; wildcard patterns are not
supported. Only HTTP and HTTPS URLs are accepted. Redirects
are followed manually so the check happens before a network request to the new
destination. A cross-origin redirect also removes request `Authorization`,
`Cookie`, and `Proxy-Authorization` values before the next request. Host-held
credentials are re-applied only if their domain matches that destination.
HTTPS-to-HTTP redirects and caller-supplied Host headers are rejected. Environment
proxy settings are disabled for this transport.

The host defaults to ten redirects, a 30-second timeout per hop, and 16 MiB of
decoded response bytes per hop. Response bodies are collected from a stream with
the byte limit checked before each append. Client `setTimeout` can reduce the
host timeout, but cannot disable it or exceed it. A client timeout of zero uses
the host limit. Host timeouts and response limits must be nonzero.

Each client has one native jar covering all domains. This lets the jar reject
insecure cookies that would shadow Secure cookies on related domains. The jar
also enforces Domain, host-only matching, Path and expiry. Copying authenticated clients keeps
cookie scope and absolute expiry deadlines. Host-supplied authentication cookie
keys are exact hosts, or leading-dot domains for subdomain access. Cookie state
belongs to each runtime installation.

The worker releases a custom client after QuickJS collects its wrapper and
all retained methods. Both default clients live for the runtime's lifetime.
Binary responses move from the worker into a QuickJS `Uint8Array` without
encoding individual bytes as JSON numbers.

Following the pinned Grayjay JSHttpClient behavior, `newClient(true)` copies
the authenticated default client's current cookies. `newClient(false)`
starts without the unauthenticated default client's other cookies. Clearing
other cookies empties the unauthenticated jar; authenticated responses update
the current authentication jar, which `clearOtherCookies` does not clear.
Use `resetAuthCookies` to restore an authenticated client to the host-supplied
cookie values. These semantics are covered by a QuickJS/local-server fixture.

The package uses a dedicated current-thread Tokio worker around wreq. This
keeps the JavaScript API synchronous and avoids nesting a Tokio runtime when
the application has already entered one.

## Deliberately unsupported

`batch`, `socket`, and the optional `HttpImp` package are not installed.
`HttpImp` remains a separate transport-impersonation package. Browser-login
automation and browser-session authentication capture are also outside this
module. The host must supply already-captured credentials through
`HttpOptions.authentication`.

There is no browser browsing context for SameSite decisions, and this module
does not claim full browser cookie or public-suffix policy. Host-only cookies
stay host-only, which is stricter than Grayjay Android's legacy root-domain
fallback. HTTP limits do not implement general JavaScript cancellation, CPU
budgets, or a complete plugin isolation policy.

## Validation

The root locked test suite passes all 42 library tests, including 14 HTTP tests.
Local TCP fixtures exercise QuickJS GET/POST calls, binary request and response
bodies, authentication, cookie persistence, separate runtime state, permitted and
denied redirects, cross-origin credential removal, response-header filtering,
body limits, declared charset decoding, and operation inside an existing Tokio
runtime. Cookie tests also check native scope and policy flags. These tests do
not establish provider-wide compatibility, live login capture, or graphical
browser integration.

The package adds direct uses of existing `futures-util` and `encoding_rs`
dependencies, plus `mime` 0.3.17 for Content-Type parsing. Existing dependency
versions and Git revision pins remain unchanged.

## Primary compatibility sources

- Grayjay [`PackageHttp.kt`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/engine/packages/PackageHttp.kt)
- Grayjay [`JSHttpClient.kt`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/api/media/platforms/js/internal/JSHttpClient.kt)
- Grayjay [`packageHttp.md`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/docs/packages/packageHttp.md)
- First-party YouTube fixture [`source.js`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/assets/scripts/source.js), which calls `http.POST(url, body, headers, false, true)` for a binary license response.

See [Media requests](media-requests.md) for the host API that applies retained source modifiers to bounded media GETs.
