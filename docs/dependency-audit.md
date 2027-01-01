# Direct dependency audit

Updated 2026-12-31. The root and CE probe use rquickjs 0.15.0 and Wry
0.58.3. Linux uses GTK 0.19, WebKitGTK 3.1 and Soup 0.9 bindings.
The DOM adapter follows dom_query 0.30.1 and its selectors 0.41 dependency.
The player merge at 5af116e has the same tree as d1bcb68. Its manifest
requires CE 5cac1478. Moving Magpie alone to CE 7321f200 would split
the shared GPUI types. Update both repositories together.

Cargo also retained the transitive core-foundation 0.10.0, generic-array
0.14.7 and target-lexicon 0.13.5 versions. These are exact requirements of
gpui_ce_wgpu, crypto-common and cfg-expr respectively. The direct
selectors dependency stays on 0.41 to share traits with dom_query.

## Wayland update

Magpie and the player now share GPUI CE `5cac1478`, which includes the
[single-backend fix](https://github.com/gpui-ce/gpui-ce/pull/379). The
[player surface change](https://github.com/Airradda/gpui-video-player/pull/9)
uses CE’s WGPU device on Linux and aligns the macOS CoreVideo dependency
with the 0.5.2 bindings used by CE. Keep both CE revisions synchronized to preserve type identity.

Sources: [crates.io API](https://crates.io/data-access),
[Wry releases](https://github.com/tauri-apps/wry/releases),
[GPUI CE](https://github.com/gpui-ce/gpui-ce), and
[player pinned manifest](https://github.com/Airradda/gpui-video-player/blob/5af116eeca126da9cb9904731796ce5243286bd0/Cargo.toml).
