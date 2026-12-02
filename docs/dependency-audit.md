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
Both are held at the manifest revisions: the player's pinned manifest explicitly
depends on GPUI CE `9a82fba4e5f1f9194a5489b7a417d164083dd67a`, matching
Magpie. Moving either independently can produce distinct GPUI types. The player
remains at `d7b93788633994573116703dc9c1d1064b35bc56` until a coordinated
upgrade is tested.

Sources: [crates.io API](https://crates.io/data-access),
[Wry releases](https://github.com/tauri-apps/wry/releases),
[GPUI CE](https://github.com/gpui-ce/gpui-ce), and
[player pinned manifest](https://github.com/Airradda/gpui-video-player/blob/d7b93788633994573116703dc9c1d1064b35bc56/Cargo.toml).
