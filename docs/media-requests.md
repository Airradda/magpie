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
not manage a download queue or resume interrupted jobs.

## Direct WebM playback

Call `media.play_webm(url)` on the plugin owner thread for a self-contained
WebM file that fits within the HTTP response cap. The method applies the
selected source's modifier, fetches the complete file and checks for HTTP
200, no Content-Range and an EBML header. GStreamer handles actual format
validation. Startup includes buffering the full file and preroll.

The returned `gpui_video_player::Video` uses a seekable GStreamer appsrc
backed by the owned bytes. The provider URL and QuickJS values stay out of
the pipeline. The session and plugin can be dropped while playback continues.
Seeking depends on the file's index. A live or unindexed WebM can reject seeks.
The player receives NV12 frames with aligned dimensions.

Run the native integration test separately from the headless plugin harness.

```nu
nix develop .#software --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo test --locked --test playback
```

The test generates a silent VP8 WebM with GStreamer, checks the modified
loopback URL and header, unloads the runtime, seeks and reads a decoded frame.
It also checks that dropping the player stops the pipeline. The app window
does not yet display the player. The test does not cover GPU presentation,
audio, live providers, adaptive playlists or segment scheduling.

## Bounded HLS playback

Use `media.play_hls_vod(url)` with a single completed media playlist and
continuous unencrypted MPEG-TS segments. The same source modifier handles
the playlist and each segment. Relative references resolve against the final
playlist URL. The host checks the full playlist and its destinations before
fetching segments, then checks each rewritten URL through the media session.

This path buffers up to 256 segments in order before starting playback.
The combined transport stream must fit the session response limit. Each
segment must contain whole 188-byte TS packets. Segment URLs are limited
to 16 KiB each. The pipeline normalizes TS output to 30 fps because the
player rejects an unknown frame rate. This can duplicate or drop frames.
Direct WebM playback keeps its existing rate negotiation.

Live playlists, automatic switching, encryption, byte ranges, discontinuities
and fragmented MP4 are unsupported. The native playback test also needs
GStreamer OpenH264 encoding, H.264 decoding, MPEG-TS and HLS plugins.
It generates a silent test pattern and verifies playback past two seconds
after unloading the runtime. It does not test network adaptation or UI display.

### Selecting a variant from a master playlist

Use `media.play_hls_master_vod(url, max_bps)` for a master playlist up to
1 MiB with self-contained variants. The host picks the highest advertised
peak BANDWIDTH at or below the positive bits-per-second limit. The first
entry wins ties. AVERAGE-BANDWIDTH does not affect selection. If no variant
fits, the call fails before requesting a media playlist.

The same modifier processes the master, the selected playlist and every
segment. Relative URLs use the final response URL at each level. The host
checks the chosen destination before fetching it. The selected variant
must meet the bounded MPEG-TS requirements above. External rendition
groups and nested masters are unsupported. Selection happens once, with
no codec probing, network speed measurement or switching during playback.

## WebVTT subtitles

Call `media.load_webvtt(url)` on the runtime owner thread to fetch an
external subtitle file using the same modifier as the selected video.
The URL must pass the session allowlist. The loader accepts a complete
HTTP 200 response with UTF-8 WebVTT data up to 1 MiB. It checks the size
after the HTTP worker applies its normal per-response limit. GStreamer's
subparse plugin extracts plain text and timing. A track with no usable
cues returns an error.

The returned track can outlive the runtime. Use `track.at(video.position())`
to iterate over the active strings after playback starts or seeks. Start
times are inclusive and end times exclusive. Treat the strings as untrusted
plain text. This API does not render captions, preserve layout or styling,
choose a language or load segmented subtitle playlists.
