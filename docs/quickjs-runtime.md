# Grayjay QuickJS runtime

`src/runtime.rs` runs each Grayjay plugin in its own `rquickjs` 0.15.0 `Runtime` and `Context`. It does not import GPUI CE or Wry. A caller that needs UI or browser work must send a plugin-domain command across its own thread boundary.

## Lifecycle

`PluginRuntime::load` creates the host, injects mutable global `source` and `config` values, and runs one classic JavaScript script. It then retains the resulting `source` object. `enable` calls `source.enable(config, {}, null)`. `enable_with_state` takes caller-supplied JSON settings and an optional saved-state string. It passes the original config object, the settings object, and the untouched saved-state string. With no saved state it passes JavaScript `null`. Calls to source methods require the enabled state. `call_source` reserves `enable` and `disable` for the lifecycle API so JavaScript callbacks and host state stay synchronized. `disable` calls `source.disable()`. If that callback fails, the runtime remains enabled and the caller can retry `disable`.

`unload` consumes the public runtime and disables an active plugin. If its disable callback fails, `unload` still consumes the runtime, so a caller that needs to handle or retry that failure must call `disable` before `unload`. Dropping `PluginRuntime` without calling `disable` or `unload` releases native memory but does not call `source.disable()`.

`PluginValue` borrows its `PluginRuntime`, so callers must drop retained values before calling `unload`. The host drops its values, context, and runtime in that order.

The current Twitch plugin defines `source.enable(conf, settings, savedState)`, reads nested settings, and parses `savedState` itself. The older YouTube declaration shows only the config argument, so it is not the full current contract. Existing one-argument plugins still work because JavaScript ignores extra arguments.

- [Twitch plugin `source.enable`](https://github.com/futo-org/grayjay-plugin-twitch/blob/master/TwitchScript.js#L71-L100)
- [Older Grayjay `Source` declaration](https://github.com/futo-org/grayjay-plugin-youtube/blob/master/plugin.d.ts)
- [Grayjay plugin development guide](https://github.com/TheDcoder/Grayjay/blob/master/plugin-development.md)

## Values and calls

`call_source` calls a source method with `source` as JavaScript `this`. `call_method` does the same for an object or function returned by a prior call. Both accept and return `PluginValue` handles. Those values wrap QuickJS `Persistent<Value>` handles instead of JSON, so a returned pager object or callable property keeps its identity after another host entry and an explicit garbage collection.

`value_from_json` and `value_to_json` are deliberate conversion points for data that does not need JavaScript identity. They are suitable for plain request arguments and model results. Do not use them for pagers, callbacks, or host objects.

`PluginValue` keeps its originating host alive, and the runtime also checks host identity before a call. A value cannot cross into another plugin.

## Opaque persistent handles

`PluginRuntime::create_handle` copies a `PluginValue`'s engine-owned `Persistent<Value>` into the runtime's handle registry and returns a `PluginHandle`. The ID has no Rust borrow or `Rc`, so a host can save it between independent requests without creating a runtime ownership cycle. `get_handle` restores a borrowed `PluginValue` only while the caller has the runtime. `call_handle` is the usual request path. It restores the retained object and invokes the named method with that object as JavaScript `this`.

Handle values never cross the JSON boundary. That keeps a pager, playback tracker, or request modifier's identity, callable methods, closures, and mutations after later host entries and `collect_garbage` calls. The implementation uses standalone `rquickjs` `0.15.0` with the `full` feature, pinned in the root [`Cargo.toml`](../Cargo.toml), and its native [`Persistent` save/restore API](https://docs.rs/rquickjs-core/0.15.0/rquickjs_core/persistent/struct.Persistent.html). It does not use `gpui-shell`, GPUI Kit, or a WebView type.

The default policy expires a handle after five minutes without a successful lookup or method call. `create_handle`, `get_handle`, and `call_handle` run expiry cleanup. A host can also call `cleanup_expired_handles` at a timer or request boundary. `load_with_handle_policy` accepts a non-zero timeout and a monotonic `HandleClock`, which makes host scheduling and tests deterministic. Cleanup and disposal drop the retained QuickJS value immediately. They do not invoke JavaScript.

Each handle pairs a process-unique runtime ID with a monotonically allocated local ID. Local IDs are never reused. Disposal and expiry remove entries from the active registry immediately, so cleanup scans only active handles. A bounded history retains detailed disposed/expired errors for the last 1024 retirements. Older stale IDs return an unknown-handle error and cannot select a newer value. Registry storage is proportional to active handles plus that fixed history, rather than total lifetime allocations. A handle supplied to another plugin runtime returns a wrong-runtime error. Runtime teardown drops the whole registry before the QuickJS context and runtime. A handle from the old runtime cannot access a replacement runtime.

The focused `src/runtime.rs` fixtures cover a mutable pager across garbage collections and host calls, disposal, expiry via a manual clock without sleeps, cross-plugin rejection, JavaScript method exceptions, and runtime replacement after teardown. They demonstrate persistent-value behavior only. They do not establish HTTP, browser, tracker, or request-modifier integration.

## Supported now

The runtime supports global scripts that populate `source`, config injection, synchronous lifecycle calls, synchronous source methods, native returned values, opaque persistent handles, and JavaScript error context with the operation and QuickJS stack when available.

`load_with_packages` installs explicitly supplied `PluginPackage` implementations before the provider script runs. `load_with_handle_policy_and_packages` combines those packages with a custom handle policy. The optional [Http package](http-package.md) uses that hook to install synchronous networking with host-supplied URL permissions and credentials. Ordinary `load` grants no network package.

The browser-independent [DOMParser package](domparser.md) is available as
global `domParser`.
The runtime also provides the bounded [Utilities package](utilities.md), source prelude encoding and query helpers, and an opt-in plugin log sink.

Browser authentication capture, module/package loading, promise scheduling, JavaScript cancellation and resource budgets, and browser/UI callbacks require separate integrations. HTTP request limits and persistent-handle expiry do not define the full plugin isolation policy.
