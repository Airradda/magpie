# Headless compatibility harness

Run the public API integration tests from the repository root.

```nu
nix develop .#software --command env NIX_CFLAGS_COMPILE= NIX_LDFLAGS= cargo test --locked --test grayjay_harness
```

The host loads the synthetic script in `tests/fixtures/synthetic.js` unchanged.
Only the HTTP test grants network access, restricted to an ephemeral loopback
fixture. No provider, real credentials, display or player is required.

| Capability | Coverage | Evidence or limitation |
| --- | --- | --- |
| Lifecycle | Synthetic | Calls before enable fail. The plugin receives config, settings and saved state. Disable and unload complete. |
| Search and paging | Synthetic | A ContentPager handle survives garbage collection, advances with its query context and fails lookup after disposal. |
| Legacy aliases and HTTP | Synthetic | A getContentDetails call reaches getVideoDetails and requests the expected local path. |
| DOMParser and Utilities | Synthetic | The fixture extracts an entity-decoded title from the response and encodes bytes with the declared Utilities package. |
| Authentication and native browser | Unrun | No login, persistent profile or WebView is exercised. |
| Media resolution and playback | Unrun | The fixture returns a title and token only. This harness does not start a player. See the separate [native playback test](media-requests.md#direct-webm-playback). |
| Real providers | Unrun | Synthetic fixtures establish no provider compatibility. |

To add a provider case, load an approved, unmodified local script with its
declared config and explicit host packages. Supply a controlled transport and
assert observable public API results. Keep external provider code and credentials
out of the repository. Record missing capabilities and unrun scenarios separately.
