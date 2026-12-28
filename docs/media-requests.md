# Media requests

Use `HttpPackage::media_session` on the QuickJS owner thread with a selected
source from that runtime. For nested source objects, use `PluginRuntime::property`
to keep methods and prototypes intact. The session borrows the runtime, so
drop the session before disabling or unloading the plugin.

```rust
let source = runtime.call_source("stream", &[])?;
let media = package.media_session(&runtime, &source)?;
let manifest = media.get(manifest_url, None)?;
let segment = media.get(segment_url, Some("bytes=0-1023"))?;
```

The caller supplies each absolute resource URL. A session calls
`getRequestModifier()` once if present, otherwise reads `requestModifier`.
A source without either uses ordinary GETs. The retained object's
`modifyRequest(url, headers)` receives the optional Range header and must
return an object with a URL string and a string-valued headers map. Its
result replaces the request, so it may move the range into the URL.
The [pinned YouTube plugin](https://github.com/futo-org/grayjay-plugin-youtube/blob/c7fff1054fbce40e0bd795b351369127ec2f3e07/YoutubeScript.js)
uses a stateful factory. The tests use synthetic sources.

The HTTP package checks ownership before creating a private worker. It omits
host login credentials and keeps response cookies within the session.
Original, rewritten and redirect destinations must satisfy the host allowlist.
Redirects follow the HTTP worker's policy without re-entering JavaScript.
Inspect the status and Content-Range before consuming a partial response.
A server may ignore Range and return the full body. The caller must decide
whether to accept that result. The session never skips bytes automatically.

## Downloading a file

Call `media.download_to(url, max_bytes, &mut output)` with a host-owned
writer. The method requests sequential ranges of up to 1 MiB, capped by
the per-response limit and remaining byte budget. Every range goes through
the same source modifier. Range requests ask for identity encoding.

The server must return HTTP 206 with a single matching Content-Range,
a known total and the expected number of uncompressed bytes. Multiple
responses require the same strong ETag. Ignored ranges, unknown sizes,
empty files and weak or missing validators on multi-request transfers
are unsupported. For a small file without range support, use a bounded
ordinary GET instead.

Write to a temporary destination. A failed transfer may leave a prefix
in the writer. Discard it on error and flush and publish the file only
after success. JavaScript has no control over the local filename.

## Integration limits

The API blocks its caller and buffers each response up to the configured
limit. Keep it off the CE UI thread. It covers individual requests, including
manifest, segment, subtitle, direct file and download chunk GETs. It does
not parse playlists, manage a download queue or resume interrupted jobs.
The pinned player gives a URI to GStreamer playbin. Its internal requests
do not yet pass through this API. Playback requires a transport adapter
that routes these requests to the runtime thread. The fixtures do not
establish live provider compatibility or native playback.
