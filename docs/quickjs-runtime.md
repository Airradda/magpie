# Grayjay QuickJS runtime

`src/runtime.rs` runs each Grayjay plugin in its own `rquickjs` 0.11.0 `Runtime` and `Context`. It does not import GPUI CE or Wry. A caller that needs UI or browser work must send a plugin-domain command across its own thread boundary.

## Lifecycle

`PluginRuntime::load` creates the host, injects mutable global `source` and `config` values, and runs one classic JavaScript script. It then retains the resulting `source` object. `enable` calls `source.enable(config, {}, null)`. `enable_with_state` takes caller-supplied JSON settings and an optional saved-state string. It passes the original config object, the settings object, and the untouched saved-state string. With no saved state it passes JavaScript `null`. Calls to source methods require the enabled state. `disable` calls `source.disable()`. If that callback fails, the runtime remains enabled and the caller can retry `disable`.

`unload` consumes the public runtime and disables an active plugin. If its disable callback fails, `unload` still consumes the runtime, so a caller that needs to handle or retry that failure must call `disable` before `unload`. Dropping `PluginRuntime` without calling `disable` or `unload` releases native memory but does not call `source.disable()`.

`PluginValue` borrows its `PluginRuntime`, so callers must drop retained values before calling `unload`. The host drops its values, context, and runtime in that order.

The current Twitch plugin defines `source.enable(conf, settings, savedState)`, reads nested settings, and parses `savedState` itself. The older YouTube declaration shows only the config argument, so it is not the full current contract. Existing one-argument plugins still work because JavaScript ignores extra arguments.

- [Twitch plugin `source.enable`](https://github.com/futo-org/grayjay-plugin-twitch/blob/master/TwitchScript.js#L71-L100)
- [Older Grayjay `Source` declaration](https://github.com/futo-org/grayjay-plugin-youtube/blob/master/plugin.d.ts)
- [Grayjay plugin development guide](https://github.com/TheDcoder/Grayjay/blob/master/plugin-development.md)

## Values and calls

`call_source` calls a source method with `source` as JavaScript `this`. `call_method` does the same for an object or function returned by a prior call. Both accept and return `PluginValue` handles. Those values wrap QuickJS `Persistent<Value>` handles instead of JSON, so a returned pager object or callable property keeps its identity after another host entry and an explicit garbage collection.

`value_from_json` and `value_to_json` are deliberate conversion points for data that does not need JavaScript identity. They are suitable for plain request arguments and model results. Do not use them for pagers, callbacks, or host objects.

`PluginValue` keeps its originating host alive, and the runtime also checks host identity before a call. A value cannot cross into another plugin. This is per-plugin ownership, not the planned general persistent-object registry.

## Supported now

The runtime supports global scripts that populate `source`, config injection, synchronous lifecycle calls, synchronous source methods, native returned values, and JavaScript error context with the operation and QuickJS stack when available.

It does not yet provide Grayjay packages such as HTTP, DOM parsing, utilities, authentication, module/package loading, promise scheduling, cancellation, resource limits, a general persistent-handle registry, or browser and UI callbacks. It also does not define the full plugin isolation policy. Those need their own host-package and browser-adapter work.
