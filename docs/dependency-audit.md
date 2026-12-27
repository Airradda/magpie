# Direct dependency audit

Audit on 2026-12-01 against crates.io stable versions and the default Git
branch heads. `cargo update` refreshed both lockfiles within the manifest
constraints. The following newer direct releases remain outside those constraints:

| Dependency | Locked | Latest stable | Reason for hold |
| --- | --- | --- | --- |
| rquickjs | 0.11.0 | 0.15.0 | Exact pin. The runtime and HTTP host use its context, value and function APIs; a version migration needs runtime and plugin compatibility testing. |
| wry | 0.57.0 | 0.58.2 | Exact pin. The probe only resolves Wry; it does not create a WebView or validate a GPUI adapter. Wry 0.58 changes Linux WebView behavior and GTK dependencies. |
| rusqlite | 0.40.2 | 0.43.0 | Outside the 0.40 Cargo requirement. A minor-version migration needs its own compatibility validation. |
| rsa | 0.9.10 | 0.10.0 | Outside the 0.9 requirement. Its `sha2` feature and the direct SHA-2 version should be checked together during migration. |
| sha2 | 0.10.9 | 0.11.3 | Outside the 0.10 requirement. Validate alongside RSA rather than assuming digest versions interoperate. |
| base64 | 0.22.1 | 0.23.1 | Outside the 0.22 requirement. The lockfile also contains 0.23.1 transitively; that does not upgrade the direct dependency. |

The remaining direct registry dependencies resolve to the stable versions returned
by the crates.io API at audit time. Latest is not a compatibility guarantee.
GPUI CE's default branch was `50ac6f68d30805bad5b29ecfd45f2f061e02170e`,
and the player default branch was `a0c0dc66ffa0034a5ee89f4b142b076e01878355`.

## Wayland update

Magpie and the player now share GPUI CE `5cac1478`, which includes the
[single-backend fix](https://github.com/gpui-ce/gpui-ce/pull/379). The
[player surface change](https://github.com/Airradda/gpui-video-player/pull/9)
uses CE’s WGPU device on Linux and aligns the macOS CoreVideo dependency
with the 0.5.2 bindings used by CE. Keep both CE revisions synchronized to preserve type identity.

Sources: [crates.io API](https://crates.io/data-access),
[Wry releases](https://github.com/tauri-apps/wry/releases),
[GPUI CE](https://github.com/gpui-ce/gpui-ce), and
[player pinned manifest](https://github.com/Airradda/gpui-video-player/blob/d1bcb68e790b6d6247d633768193762104eeab2f/Cargo.toml).
