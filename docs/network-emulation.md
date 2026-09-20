# GrayJay plugin network emulation

Observed against the upstream GrayJay and FUTO plugin sources on 2026-09-20.

Magpie should treat client identity as two separate things:

1. The application or browser identity carried in URLs, API request bodies, headers, cookies, and User-Agent strings.
2. The wire identity produced by TLS, HTTP/1 header behavior, and HTTP/2 settings.

A plugin can imitate one client at the API layer while using a different transport fingerprint. Matching only the User-Agent is therefore not enough for sources that use anti-bot or client-fingerprint checks.

## GrayJay's HttpImp model

GrayJay exposes an optional `HttpImp` plugin package as `httpimp`. Its Android implementation is backed by `curl-impersonate`. The current host default impersonation target is `chrome136`, and requests can override both the target and whether curl-impersonate supplies its built-in headers.

Magpie should provide the same host concept on top of `wreq` rather than exposing `wreq` directly to plugins. The compatibility layer should accept GrayJay-style impersonation target names and translate them to `wreq-util` profiles.

Initial mappings:

| GrayJay target | Magpie / wreq mapping | Status |
| --- | --- | --- |
| `chrome136` | `Profile::Chrome136` | Direct mapping |
| `chrome131_android` | `Profile::Chrome131` with `Platform::Android` | Equivalent profile composition to validate |

`wreq` supports request-level emulation, so a plugin does not require a dedicated HTTP client for every profile. Magpie can still cache clients where that improves connection reuse.

## Current FUTO plugins

### Twitch

Twitch is the clearest example of full transport impersonation.

The plugin optionally requests `HttpImp`. When impersonation is enabled it chooses:

- Desktop: `chrome136`
- Android: `chrome131_android`

The plugin identifies its Twitch API client as `ClientApp: "web"`. Its fallback User-Agent is a Windows Chrome browser on desktop and an Android Chrome browser on mobile. This means the intended identity is Twitch's web client in Chrome, not the native Twitch Android application.

Magpie target:

- Desktop: Chrome 136 on a desktop platform, with the plugin's headers and Twitch web API identity.
- Android compatibility mode: Chrome 131 on Android.
- Preserve the plugin's ability to enable impersonation separately for API and media requests.

Sources:

- https://github.com/futo-org/grayjay-plugin-twitch/blob/master/TwitchScript.js
- https://github.com/futo-org/grayjay-plugin-twitch/blob/master/TwitchConfig.json

### Kick

Kick also declares `HttpImp` as an optional package. The current script changes its browser identity according to the GrayJay build platform:

- Desktop: Linux x86_64, Chrome 140 User-Agent
- Mobile: Android 14, Chrome 131 User-Agent

The script uses `httpimp` when it is available for some requests, but the current code does not set a named curl-impersonate target in the same explicit way Twitch does. Magpie should therefore preserve the plugin-selected headers and make HttpImp available without silently guessing a different browser version.

Sources:

- https://github.com/futo-org/grayjay-plugin-kick/blob/master/KickScript.js
- https://github.com/futo-org/grayjay-plugin-kick/blob/master/KickConfig.json

### YouTube

YouTube should not be modeled as one browser profile. The current plugin mixes several client identities depending on the job.

The plugin configuration uses mobile Android Chrome User-Agents for captcha and authentication. Its settings and changelog also explicitly reference iOS playback sources, HTML5 livestreams, and Android sources working on desktop. In other words, the playback/API strategy can switch between YouTube client families while login still looks like a mobile browser.

The current YouTube config does not request `HttpImp`, so transport impersonation is not presently a declared requirement for the plugin. Magpie should still keep API client identity separate from transport identity so a later plugin version can request HttpImp without forcing a redesign.

Sources:

- https://github.com/futo-org/grayjay-plugin-youtube/blob/master/YoutubeConfig.json
- https://github.com/futo-org/grayjay-plugin-youtube/blob/master/YoutubeScript.js

### Rumble

Rumble currently uses a Windows Firefox 91 User-Agent for its normal HTTP requests. Its plugin config requests `Http` and `DOMParser`, not `HttpImp`.

This is currently header-level browser identity rather than explicit TLS/HTTP2 impersonation.

Sources:

- https://github.com/futo-org/grayjay-plugin-rumble/blob/master/RumbleScript.js
- https://github.com/futo-org/grayjay-plugin-rumble/blob/master/RumbleConfig.json

### Odysee

Odysee currently sends a Windows desktop Edge 134 User-Agent for normal requests. Its authentication configuration uses an Android 12 Chrome 120 User-Agent.

Like Rumble, the current plugin does not declare `HttpImp`, so these are application/header identities rather than an explicit request for matching TLS and HTTP/2 fingerprints.

Sources:

- https://github.com/futo-org/grayjay-plugin-odysee/blob/master/OdyseeScript.js
- https://github.com/futo-org/grayjay-plugin-odysee/blob/master/OdyseeConfig.json

## Host design for Magpie

The plugin HTTP layer should keep the ordinary GrayJay `Http` behavior separate from the optional `HttpImp` behavior:

```text
plugin
  |
  +-- http ------> ordinary Magpie HTTP policy
  |
  +-- httpimp ---> Magpie impersonating HTTP policy
                      |
                      +-- GrayJay target parser
                      +-- wreq / wreq-util emulation
                      +-- cookie/session store
                      +-- per-request header policy
                      +-- media-request policy
```

Do not choose an emulation profile from the service name alone. Prefer, in order:

1. An explicit `impersonateTarget` supplied by the plugin.
2. A default target set by the plugin through the HttpImp client.
3. Magpie's compatibility default for HttpImp.

Normal `Http` requests should not receive browser transport impersonation unless the plugin asks for it. This keeps behavior close to GrayJay and avoids turning every request into a moving browser fingerprint.
