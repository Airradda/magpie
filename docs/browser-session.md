# Browser session

`magpie::browser` defines the app-facing browser contract. It contains no
GPUI CE, Wry, GTK, WebKitGTK, WebView2, or WKWebView types. A native adapter
will implement `BrowserSessionFactory` and `BrowserSession` later.

Each `BrowserSessionOptions` contains one `BrowserProfile`. The profile's
`PluginProfileId` scopes the session. An adapter must not share a cookie jar,
native data directory, or WebView context between different profile IDs. An
`Ephemeral` profile has no persistence requirement. `Persistent { data_dir }`
requests a per-plugin persistent store. It only succeeds when
`PersistentProfileStorage` appears in the reported capabilities.

The contract deliberately does not assume that every backend can do every
job. `BrowserCapabilities` identifies support for cookie access, JavaScript
evaluation, user-agent configuration, persistent storage, and request
observation. Commands for an unavailable feature return
`BrowserError::Unsupported`. For request observation, that means an adapter
must reject the command if it cannot supply the requested request or response
header scope. A navigation callback alone does not satisfy this contract.

`next_event` is non-blocking, so a CE adapter can call it from its own UI-loop
integration. Events only use browser-domain values such as URLs, headers, and
JSON. They never contain a CE window, entity, context, or element.

`close` is idempotent. The adapter releases its native WebView and event-loop
resources, emits one `Closed` event, and rejects later commands with
`BrowserError::Closed`. This is a session-lifecycle contract, not proof that a
specific native backend can embed in a CE window or persist its profile.

The interface puts no `Send` or `Sync` bound on a factory, session, callback,
or future. That leaves native WebViews and GTK/GLib-backed implementations on
their required UI thread.

The shape covers the Grayjay browser-related needs visible in its public
desktop source: URL-dependent browser state, navigator/user-agent behavior,
and JavaScript-driven browser simulation. It does not copy that simulator or
claim that a real WebView provides its fingerprinting behavior. See the
[upstream browser builder](https://github.com/futo-org/Grayjay.Desktop/blob/master/Grayjay.ClientServer/Browser/BrowserSimulatorBuilder.cs).
