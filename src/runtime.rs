//! Grayjay plugin execution on a standalone QuickJS host.
//!
//! This module owns no GPUI or browser types. Code that needs UI or WebView work
//! must cross an application-defined message boundary before it reaches either
//! system.

use std::{
    cell::Cell,
    marker::PhantomData,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use rquickjs::{
    Context, Ctx, Error as QuickJsError, Exception, FromJs, Function, IntoJs, Object, Persistent,
    Runtime, Value, function::Args,
};
use serde_json::Value as JsonValue;
use thiserror::Error;

static NEXT_RUNTIME_ID: AtomicU64 = AtomicU64::new(1);

/// The lifecycle state of one loaded Grayjay script.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginState {
    /// The script has loaded, but `source.enable(config, settings, savedState)` has not run.
    Loaded,
    /// `source.enable(config, settings, savedState)` completed successfully.
    Enabled,
}

/// Errors from loading or calling a plugin.
#[derive(Debug, Error)]
pub enum PluginError {
    #[error("plugin {plugin_id} is already enabled")]
    AlreadyEnabled { plugin_id: String },

    #[error("plugin {plugin_id} is not enabled")]
    NotEnabled { plugin_id: String },

    #[error("plugin {plugin_id} has no callable source.{method} method")]
    MissingMethod { plugin_id: String, method: String },

    #[error(
        "plugin value belongs to runtime {actual_runtime}, but runtime {expected_runtime} received it"
    )]
    WrongRuntime {
        expected_runtime: u64,
        actual_runtime: u64,
    },

    #[error("could not encode {name} as JSON: {source}")]
    JsonEncode {
        name: &'static str,
        #[source]
        source: serde_json::Error,
    },

    #[error("could not decode JavaScript result as JSON: {source}")]
    JsonDecode {
        #[source]
        source: serde_json::Error,
    },

    #[error("JavaScript returned undefined, which has no JSON representation")]
    UndefinedJson,

    #[error("plugin {plugin_id} failed while {operation}: {message}{stack}")]
    JavaScript {
        plugin_id: String,
        operation: String,
        message: String,
        stack: ErrorStack,
    },
}

/// A JavaScript stack formatted for a [`PluginError`].
#[derive(Debug)]
pub struct ErrorStack(Option<String>);

impl std::fmt::Display for ErrorStack {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(stack) => write!(formatter, "\n{stack}"),
            None => Ok(()),
        }
    }
}

/// A loaded Grayjay script and its private QuickJS host.
///
/// One instance creates one [`Runtime`] and one [`Context`]. It deliberately is
/// neither a UI object nor a cross-thread command queue. The caller owns its
/// thread boundary.
struct PluginHost {
    plugin_id: String,
    runtime_id: u64,
    state: Cell<PluginState>,

    // Persistent values must precede `context` and `runtime`: Rust drops fields
    // in declaration order, so QuickJS values disappear before their host.
    source: Persistent<Value<'static>>,
    config: Persistent<Value<'static>>,
    context: Context,
    runtime: Runtime,
}

/// A loaded plugin runtime.
///
/// Call [`Self::disable`] or [`Self::unload`] to run lifecycle callbacks.
/// Dropping this value only releases native resources and does not call
/// `source.disable()`.
pub struct PluginRuntime {
    host: Rc<PluginHost>,
}

/// A JavaScript value retained by a particular [`PluginRuntime`].
///
/// The lifetime borrows the runtime, so callers must drop retained values before
/// consuming that runtime with [`PluginRuntime::unload`]. This retains the native
/// QuickJS value, so object identity and callable properties survive later host
/// entries and garbage collection.
#[derive(Clone)]
pub struct PluginValue<'runtime> {
    value: Persistent<Value<'static>>,
    host: Rc<PluginHost>,
    _runtime: PhantomData<&'runtime PluginRuntime>,
}

impl PluginRuntime {
    /// Create a plugin runtime, inject `source` and `config`, then run its script.
    ///
    /// `config` must be JSON because it crosses the Rust-to-plugin boundary. Values
    /// returned by this API stay as native JavaScript values instead.
    pub fn load(
        plugin_id: impl Into<String>,
        script: &str,
        config: &JsonValue,
    ) -> Result<Self, PluginError> {
        let plugin_id = plugin_id.into();
        let runtime = Runtime::new().map_err(|error| {
            Self::quickjs_error_without_context(&plugin_id, "creating the QuickJS runtime", error)
        })?;
        let context = Context::full(&runtime).map_err(|error| {
            Self::quickjs_error_without_context(&plugin_id, "creating the QuickJS context", error)
        })?;
        let config_json =
            serde_json::to_string(config).map_err(|source| PluginError::JsonEncode {
                name: "plugin config",
                source,
            })?;

        let (source, config) = context.with(|ctx| {
            let result = (|| {
                let globals = ctx.globals();
                let source = Object::new(ctx.clone())?;
                let config = ctx.json_parse(config_json.as_str())?;

                ctx.eval::<(), _>(include_str!("models/grayjay.js"))?;
                globals.set("source", source)?;
                globals.set("config", config.clone())?;
                ctx.eval::<(), _>(script)?;

                let source: Value<'_> = globals.get("source")?;
                Object::from_value(source.clone())?;
                Ok::<_, QuickJsError>((
                    Persistent::save(&ctx, source),
                    Persistent::save(&ctx, config),
                ))
            })();
            result
                .map_err(|error| Self::quickjs_error(&ctx, &plugin_id, "loading its script", error))
        })?;

        Ok(Self {
            host: Rc::new(PluginHost {
                plugin_id,
                runtime_id: NEXT_RUNTIME_ID.fetch_add(1, Ordering::Relaxed),
                state: Cell::new(PluginState::Loaded),
                source,
                config,
                context,
                runtime,
            }),
        })
    }

    /// Return the plugin's identifier supplied to [`Self::load`].
    pub fn plugin_id(&self) -> &str {
        &self.host.plugin_id
    }

    /// Return the current lifecycle state.
    pub fn state(&self) -> PluginState {
        self.host.state.get()
    }

    /// Call `source.enable(config, {}, null)`.
    ///
    /// Use [`Self::enable_with_state`] when the host has plugin settings or a
    /// saved-state string to restore.
    pub fn enable(&mut self) -> Result<(), PluginError> {
        self.enable_with_state(&JsonValue::Object(Default::default()), None)
    }

    /// Call `source.enable(config, settings, savedState)`.
    ///
    /// This passes the same JavaScript config object created by [`Self::load`].
    /// `settings` crosses the Rust-to-JavaScript boundary as JSON. `saved_state`
    /// crosses as its original JavaScript string, so the plugin controls any
    /// parsing. When it is `None`, the third argument is JavaScript `null`.
    pub fn enable_with_state(
        &mut self,
        settings: &JsonValue,
        saved_state: Option<&str>,
    ) -> Result<(), PluginError> {
        if self.state() == PluginState::Enabled {
            return Err(PluginError::AlreadyEnabled {
                plugin_id: self.host.plugin_id.clone(),
            });
        }

        let settings_json =
            serde_json::to_string(settings).map_err(|source| PluginError::JsonEncode {
                name: "plugin settings",
                source,
            })?;
        let (settings, saved_state) = self.host.context.with(|ctx| {
            let result = (|| {
                let settings = ctx.json_parse(settings_json.as_str())?;
                let saved_state = match saved_state {
                    Some(saved_state) => saved_state.into_js(&ctx)?,
                    None => Value::new_null(ctx.clone()),
                };
                Ok::<_, QuickJsError>((
                    Persistent::save(&ctx, settings),
                    Persistent::save(&ctx, saved_state),
                ))
            })();
            result.map_err(|error| {
                Self::quickjs_error(
                    &ctx,
                    &self.host.plugin_id,
                    "creating enable arguments",
                    error,
                )
            })
        })?;
        let arguments = [self.host.config.clone(), settings, saved_state];
        self.invoke("source.enable", &self.host.source, "enable", &arguments)?;
        self.host.state.set(PluginState::Enabled);
        Ok(())
    }

    /// Call `source.disable()`.
    ///
    /// If the callback fails, the runtime remains enabled and the caller can retry.
    pub fn disable(&mut self) -> Result<(), PluginError> {
        self.require_enabled()?;
        self.invoke("source.disable", &self.host.source, "disable", &[])?;
        self.host.state.set(PluginState::Loaded);
        Ok(())
    }

    /// Consume the plugin host after disabling an enabled plugin.
    ///
    /// If the disable callback fails, this method still consumes the runtime. Call
    /// [`Self::disable`] first when the caller needs to handle or retry that error.
    pub fn unload(mut self) -> Result<(), PluginError> {
        if self.state() == PluginState::Enabled {
            self.disable()?;
        }
        Ok(())
    }

    /// Create a native JavaScript value from JSON for an argument whose identity
    /// does not need to survive serialization.
    pub fn value_from_json(&self, value: &JsonValue) -> Result<PluginValue<'_>, PluginError> {
        let json = serde_json::to_string(value).map_err(|source| PluginError::JsonEncode {
            name: "method argument",
            source,
        })?;
        let persistent = self.host.context.with(|ctx| {
            ctx.json_parse(json)
                .map(|value| Persistent::save(&ctx, value))
                .map_err(|error| {
                    Self::quickjs_error(&ctx, &self.host.plugin_id, "creating an argument", error)
                })
        })?;
        Ok(self.retained(persistent))
    }

    /// Convert a returned JavaScript value to JSON at an explicit boundary.
    ///
    /// Do not use this when a caller needs object identity or functions. Pass the
    /// [`PluginValue`] to [`Self::call_source`] or [`Self::call_method`] instead.
    pub fn value_to_json(&self, value: &PluginValue<'_>) -> Result<JsonValue, PluginError> {
        self.check_value(value)?;
        let text = self.host.context.with(|ctx| {
            let value = value.value.clone().restore(&ctx).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, "restoring a value", error)
            })?;
            let text = ctx
                .json_stringify(value)
                .map_err(|error| {
                    Self::quickjs_error(&ctx, &self.host.plugin_id, "serializing a value", error)
                })?
                .ok_or(PluginError::UndefinedJson)?;
            text.to_string().map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, "serializing a value", error)
            })
        })?;
        serde_json::from_str(&text).map_err(|source| PluginError::JsonDecode { source })
    }

    /// Call an enabled `source` method with retained JavaScript arguments.
    pub fn call_source<'runtime>(
        &'runtime self,
        method: &str,
        arguments: &[PluginValue<'runtime>],
    ) -> Result<PluginValue<'runtime>, PluginError> {
        self.require_enabled()?;
        let arguments = self.arguments(arguments)?;
        let value = self.invoke(
            &format!("source.{method}"),
            &self.host.source,
            method,
            &arguments,
        )?;
        Ok(self.retained(value))
    }

    /// Call a method on a retained JavaScript object or function receiver.
    pub fn call_method<'runtime>(
        &'runtime self,
        receiver: &PluginValue<'runtime>,
        method: &str,
        arguments: &[PluginValue<'runtime>],
    ) -> Result<PluginValue<'runtime>, PluginError> {
        self.require_enabled()?;
        self.check_value(receiver)?;
        let arguments = self.arguments(arguments)?;
        let value = self.invoke(method, &receiver.value, method, &arguments)?;
        Ok(self.retained(value))
    }

    /// Ask QuickJS to collect unreferenced values in this plugin's host.
    pub fn collect_garbage(&self) {
        self.host.runtime.run_gc();
    }

    fn require_enabled(&self) -> Result<(), PluginError> {
        if self.state() == PluginState::Enabled {
            Ok(())
        } else {
            Err(PluginError::NotEnabled {
                plugin_id: self.host.plugin_id.clone(),
            })
        }
    }

    fn retained<'runtime>(
        &'runtime self,
        value: Persistent<Value<'static>>,
    ) -> PluginValue<'runtime> {
        PluginValue {
            value,
            host: Rc::clone(&self.host),
            _runtime: PhantomData,
        }
    }

    fn check_value(&self, value: &PluginValue<'_>) -> Result<(), PluginError> {
        if Rc::ptr_eq(&value.host, &self.host) {
            Ok(())
        } else {
            Err(PluginError::WrongRuntime {
                expected_runtime: self.host.runtime_id,
                actual_runtime: value.host.runtime_id,
            })
        }
    }

    fn arguments(
        &self,
        arguments: &[PluginValue<'_>],
    ) -> Result<Vec<Persistent<Value<'static>>>, PluginError> {
        arguments
            .iter()
            .map(|argument| {
                self.check_value(argument)?;
                Ok(argument.value.clone())
            })
            .collect()
    }

    fn invoke(
        &self,
        operation: &str,
        receiver: &Persistent<Value<'static>>,
        arguments_method: &str,
        arguments: &[Persistent<Value<'static>>],
    ) -> Result<Persistent<Value<'static>>, PluginError> {
        self.host.context.with(|ctx| {
            let receiver = receiver.clone().restore(&ctx).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
            })?;
            let receiver = Object::from_value(receiver).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
            })?;
            let function: Option<Function<'_>> =
                receiver.get(arguments_method).map_err(|error| {
                    Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
                })?;
            let function = function.ok_or_else(|| PluginError::MissingMethod {
                plugin_id: self.host.plugin_id.clone(),
                method: arguments_method.to_owned(),
            })?;

            let mut call_arguments = Args::new(ctx.clone(), arguments.len());
            call_arguments.this(receiver).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
            })?;
            for argument in arguments {
                let argument = argument.clone().restore(&ctx).map_err(|error| {
                    Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
                })?;
                call_arguments.push_arg(argument).map_err(|error| {
                    Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
                })?;
            }
            let returned: Value<'_> = call_arguments.apply(&function).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
            })?;
            Ok(Persistent::save(&ctx, returned))
        })
    }

    fn quickjs_error(
        ctx: &Ctx<'_>,
        plugin_id: &str,
        operation: &str,
        error: QuickJsError,
    ) -> PluginError {
        if matches!(error, QuickJsError::Exception) {
            let exception = ctx.catch();
            if let Ok(exception) = Exception::from_js(ctx, exception) {
                return PluginError::JavaScript {
                    plugin_id: plugin_id.to_owned(),
                    operation: operation.to_owned(),
                    message: exception
                        .message()
                        .unwrap_or_else(|| "JavaScript exception without a message".to_owned()),
                    stack: ErrorStack(exception.stack()),
                };
            }
            return PluginError::JavaScript {
                plugin_id: plugin_id.to_owned(),
                operation: operation.to_owned(),
                message: "JavaScript threw a non-Error value".to_owned(),
                stack: ErrorStack(None),
            };
        }
        Self::quickjs_error_without_context(plugin_id, operation, error)
    }

    fn quickjs_error_without_context(
        plugin_id: &str,
        operation: &str,
        error: QuickJsError,
    ) -> PluginError {
        PluginError::JavaScript {
            plugin_id: plugin_id.to_owned(),
            operation: operation.to_owned(),
            message: error.to_string(),
            stack: ErrorStack(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{PluginError, PluginRuntime, PluginState};

    const LIFECYCLE_FIXTURE: &str = r#"
        source.enable = function (received, settings, savedState) {
            if (this !== source) throw new Error("enable lost source this");
            if (received !== config) throw new Error("enable received a different config object");
            if (settings.fail) throw new Error("cannot enable with these settings");
            this.events = [{
                kind: "enable",
                configName: received.name,
                nestedSetting: settings.nested.value,
                savedState: savedState,
                savedStateIsNull: savedState === null,
            }];
        };
        source.disable = function () {
            if (this !== source) throw new Error("disable lost source this");
            this.events.push("disable");
        };
        source.describe = function (argument) {
            if (this !== source) throw new Error("method lost source this");
            return { configName: config.name, events: this.events, argument: argument };
        };
    "#;

    #[test]
    fn injects_enable_settings_and_saved_state_then_observes_lifecycle() {
        let mut plugin =
            PluginRuntime::load("fixture", LIFECYCLE_FIXTURE, &json!({ "name": "Tube" }))
                .expect("load fixture");
        assert_eq!(plugin.state(), PluginState::Loaded);

        assert!(matches!(
            plugin.call_source("describe", &[]),
            Err(PluginError::NotEnabled { .. })
        ));

        let saved_state = r#"{"token":"state-is-plugin-data"}"#;
        plugin
            .enable_with_state(
                &json!({ "nested": { "value": "initial setting" } }),
                Some(saved_state),
            )
            .expect("enable fixture");
        assert_eq!(plugin.state(), PluginState::Enabled);
        let argument = plugin
            .value_from_json(&json!({ "query": "cats" }))
            .expect("create argument");
        let description = plugin
            .call_source("describe", &[argument])
            .expect("call source method");
        assert_eq!(
            plugin
                .value_to_json(&description)
                .expect("serialize result"),
            json!({
                "configName": "Tube",
                "events": [{
                    "kind": "enable",
                    "configName": "Tube",
                    "nestedSetting": "initial setting",
                    "savedState": saved_state,
                    "savedStateIsNull": false,
                }],
                "argument": { "query": "cats" },
            })
        );

        plugin.disable().expect("disable fixture");
        assert_eq!(plugin.state(), PluginState::Loaded);
        let error = plugin
            .enable_with_state(
                &json!({ "nested": { "value": "rejected setting" }, "fail": true }),
                None,
            )
            .expect_err("failing enable should leave the lifecycle state unchanged");
        assert!(error.to_string().contains(
            "plugin fixture failed while source.enable: cannot enable with these settings"
        ));
        assert_eq!(plugin.state(), PluginState::Loaded);

        plugin
            .enable_with_state(&json!({ "nested": { "value": "updated setting" } }), None)
            .expect("enable fixture with updated settings");
        let description = plugin
            .call_source("describe", &[])
            .expect("describe re-enabled fixture");
        assert_eq!(
            plugin
                .value_to_json(&description)
                .expect("serialize re-enabled result"),
            json!({
                "configName": "Tube",
                "events": [{
                    "kind": "enable",
                    "configName": "Tube",
                    "nestedSetting": "updated setting",
                    "savedState": null,
                    "savedStateIsNull": true,
                }],
            })
        );
        plugin.unload().expect("unload fixture");
    }

    #[test]
    fn enables_one_argument_plugins_with_the_default_settings_and_state() {
        let mut plugin = PluginRuntime::load(
            "one-argument",
            r#"
                source.enable = function (received) {
                    if (this !== source) throw new Error("enable lost source this");
                    this.configName = received.name;
                };
                source.disable = function () {};
                source.describe = function () { return this.configName; };
            "#,
            &json!({ "name": "Tube" }),
        )
        .expect("load one-argument fixture");

        plugin.enable().expect("enable one-argument fixture");
        let description = plugin
            .call_source("describe", &[])
            .expect("describe one-argument fixture");
        assert_eq!(
            plugin
                .value_to_json(&description)
                .expect("serialize result"),
            json!("Tube")
        );
    }

    #[test]
    fn calls_methods_with_native_arguments_and_this_binding() {
        let mut plugin = PluginRuntime::load(
            "arguments",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.makeCallable = function () {
                    return function () { return this.value * 2; };
                };
                source.acceptCallable = function (argument) {
                    return argument.call({ value: 21 });
                };
            "#,
            &json!({}),
        )
        .expect("load fixture");
        plugin.enable().expect("enable fixture");

        let callable = plugin
            .call_source("makeCallable", &[])
            .expect("return a callable value");
        let result = plugin
            .call_source("acceptCallable", &[callable])
            .expect("call a native returned function without serializing it");
        assert_eq!(
            plugin.value_to_json(&result).expect("serialize number"),
            json!(42)
        );
    }

    #[test]
    fn retains_returned_objects_across_host_entries_and_gc() {
        let mut plugin = PluginRuntime::load(
            "retention",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.makePager = function (initial) {
                    return {
                        total: initial,
                        next: function (increment) {
                            this.total += increment;
                            return { total: this.total, self: this };
                        }
                    };
                };
            "#,
            &json!({}),
        )
        .expect("load fixture");
        plugin.enable().expect("enable fixture");

        let initial = plugin
            .value_from_json(&json!(3))
            .expect("create initial value");
        let pager = plugin
            .call_source("makePager", &[initial])
            .expect("return a native pager object");

        for (increment, total) in [(2, 5), (4, 9)] {
            plugin.collect_garbage();
            let increment = plugin
                .value_from_json(&json!(increment))
                .expect("create increment");
            let result = plugin
                .call_method(&pager, "next", &[increment])
                .expect("call retained object after GC");
            assert_eq!(
                plugin.value_to_json(&result).expect("serialize result"),
                json!({ "total": total, "self": { "total": total } })
            );
        }
    }

    #[test]
    fn reports_script_and_lifecycle_exceptions_with_context() {
        let error =
            match PluginRuntime::load("broken", "throw new Error('load failed');", &json!({})) {
                Ok(_) => panic!("loading should surface the JavaScript exception"),
                Err(error) => error,
            };
        assert!(
            error
                .to_string()
                .contains("plugin broken failed while loading its script: load failed")
        );

        let mut plugin = PluginRuntime::load(
            "throws",
            r#"
                source.enable = function () { throw new Error("cannot enable"); };
                source.disable = function () {};
            "#,
            &json!({}),
        )
        .expect("load fixture");
        let error = plugin.enable().expect_err("enable should fail");
        assert!(
            error
                .to_string()
                .contains("plugin throws failed while source.enable: cannot enable")
        );
        assert_eq!(plugin.state(), PluginState::Loaded);
    }

    #[test]
    fn rejects_cross_runtime_native_values() {
        let script = "source.enable = function () {}; source.disable = function () {}; source.echo = value => value;";
        let mut left = PluginRuntime::load("left", script, &json!({})).expect("load left");
        let mut right = PluginRuntime::load("right", script, &json!({})).expect("load right");
        left.enable().expect("enable left");
        right.enable().expect("enable right");

        let value = left.value_from_json(&json!(1)).expect("create left value");
        assert!(matches!(
            right.call_source("echo", &[value]),
            Err(PluginError::WrongRuntime { .. })
        ));
    }

    #[test]
    fn grayjay_model_callbacks_keep_their_receiver_and_retained_mutation() {
        let mut plugin = PluginRuntime::load(
            "model-callbacks",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.makeComment = function () {
                    let comment;
                    const callback = function (increment) {
                        if (this !== comment) throw new Error("comment receiver changed");
                        this.context.calls += increment;
                        return this;
                    };
                    comment = new PlatformComment({ context: { calls: 0 }, getReplies: callback });
                    return comment;
                };
                source.makeDetails = function () {
                    let details;
                    const callback = function () {
                        if (this !== details) throw new Error("detail receiver changed");
                        this.recommendationCalls = (this.recommendationCalls || 0) + 1;
                        return this;
                    };
                    details = new PlatformVideoDetails({ getContentRecommendations: callback });
                    return details;
                };
            "#,
            &json!({}),
        )
        .expect("load model callback fixture");
        plugin.enable().expect("enable model callback fixture");

        let comment = plugin
            .call_source("makeComment", &[])
            .expect("return comment with callback");
        let increment = plugin.value_from_json(&json!(3)).expect("create increment");
        let comment = plugin
            .call_method(&comment, "getReplies", &[increment])
            .expect("invoke preserved comment callback");
        assert_eq!(
            plugin
                .value_to_json(&comment)
                .expect("serialize mutated comment"),
            json!({
                "plugin_type": "Comment", "contextUrl": "", "author": {
                    "id": { "platform": "", "claimType": 0, "claimFieldType": -1 },
                    "name": "", "url": "", "thumbnail": null,
                },
                "message": "", "rating": { "type": 1, "likes": 0 }, "date": 0,
                "replyCount": 0, "context": { "calls": 3 },
            })
        );

        let details = plugin
            .call_source("makeDetails", &[])
            .expect("return details with callback");
        let details = plugin
            .call_method(&details, "getContentRecommendations", &[])
            .expect("invoke preserved recommendation callback");
        assert_eq!(
            plugin
                .value_to_json(&details)
                .expect("serialize mutated details"),
            json!({
                "contentType": 1,
                "id": { "platform": "", "claimType": 0, "claimFieldType": -1 },
                "name": "", "thumbnails": { "sources": [] }, "datetime": 0, "url": "",
                "plugin_type": "PlatformVideoDetails", "duration": -1, "viewCount": -1,
                "playbackTime": -1, "isLive": false, "isShort": false,
                "description": "", "video": {}, "dash": null, "hls": null, "live": null,
                "rating": null, "subtitles": [], "recommendationCalls": 1,
            })
        );
    }

    #[test]
    fn grayjay_pager_defaults_are_terminal_and_subclasses_may_return_self() {
        let mut plugin = PluginRuntime::load(
            "pager-defaults",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.inspect = function () {
                    const context = { cursor: "kept" };
                    const pagerChecks = [
                        [new ContentPager([1], true, context), ContentPager],
                        [new VideoPager([1], true, context), VideoPager],
                        [new ChannelPager([1], true, context), ChannelPager],
                        [new PlaylistPager([1], true, context), PlaylistPager],
                        [new CommentPager([1], true, context), CommentPager],
                        [new LiveEventPager([1], true, context), LiveEventPager],
                    ].map(([pager, expectedType]) => {
                        const next = pager.nextPage();
                        return {
                            same: next === pager, type: next instanceof expectedType,
                            results: next.results.length, hasMore: next.hasMore,
                            sameContext: next.context === context,
                        };
                    });
                    class SelfVideoPager extends VideoPager {
                        nextPage() { return this; }
                    }
                    const selfPager = new SelfVideoPager([1], true, context);
                    return {
                        pagerChecks,
                        subclassCanReturnSelf: selfPager.nextPage() === selfPager,
                    };
                };
            "#,
            &json!({}),
        )
        .expect("load pager fixture");
        plugin.enable().expect("enable pager fixture");
        let result = plugin.call_source("inspect", &[]).expect("inspect pagers");
        assert_eq!(
            plugin
                .value_to_json(&result)
                .expect("serialize pager inspection"),
            json!({
                "pagerChecks": [
                    { "same": false, "type": true, "results": 0, "hasMore": false, "sameContext": true },
                    { "same": false, "type": true, "results": 0, "hasMore": false, "sameContext": true },
                    { "same": false, "type": true, "results": 0, "hasMore": false, "sameContext": true },
                    { "same": false, "type": true, "results": 0, "hasMore": false, "sameContext": true },
                    { "same": false, "type": true, "results": 0, "hasMore": false, "sameContext": true },
                    { "same": false, "type": true, "results": 0, "hasMore": false, "sameContext": true },
                ],
                "subclassCanReturnSelf": true,
            })
        );
    }

    #[test]
    fn grayjay_current_defaults_constants_and_data_constructors_match_source() {
        let mut plugin = PluginRuntime::load(
            "model-data",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.models = function () {
                    const live = new HLSSource({ url: "live.m3u8" });
                    const current = new PlatformVideoDetails({ live: live });
                    const legacy = new PlatformVideoDetails({ live: [{ name: "legacy" }] });
                    let filterError;
                    try { new FilterGroup(); } catch (error) {
                        filterError = {
                            scriptException: error instanceof ScriptException,
                            pluginType: error.plugin_type, message: error.message,
                        };
                    }
                    const web = new PlatformWebDetails({ html: "<p>web</p>" });
                    const article = new PlatformArticleDetails({
                        segments: [new ArticleHeaderSegment("Heading", 2)],
                    });
                    const drm = new DashWidevineSource({
                        url: "stream.mpd", language: Language.ENGLISH, original: true,
                        licenseUri: "license", serviceCertificate: "cert",
                    });
                    const raw = new DashManifestRawSource({ url: "raw.mpd" });
                    const ump = new UMPSource({ url: "ump" });
                    const rawAudio = new DashManifestRawAudioSource({ url: "audio.mpd" });
                    return {
                        contentThumbnails: new PlatformContent().thumbnails.sources.length,
                        playlistVideoCount: new PlatformPlaylist().videoCount,
                        nullPlaybackDateIsUndefined: new PlatformVideo({ playbackDate: null }).playbackDate === undefined,
                        video: new PlatformVideo({ isShort: 1, playbackTime: 12, playbackDate: 34 }),
                        source: new VideoUrlSource({ language: Language.ENGLISH, original: true }),
                        raid: new LiveEventRaid("url", "name", "thumbnail", false),
                        currentSubtitleCount: current.subtitles.length,
                        currentLiveType: current.live.plugin_type,
                        legacySubtitle: legacy.subtitles[0].name,
                        filterError,
                        type: Type.Feed.Shorts,
                        language: Language.UNKNOWN,
                        web: { type: web.plugin_type, contentType: web.contentType, html: web.html },
                        article: { type: article.plugin_type, segmentType: article.segments[0].type },
                        drm: {
                            type: drm.plugin_type, language: drm.language, original: drm.original,
                            licenseUri: drm.licenseUri, certificate: drm.serviceCertificate,
                        },
                        raw: { type: raw.plugin_type, language: raw.language },
                        ump: { type: ump.plugin_type, clientName: ump.clientName, formats: ump.videoFormats.length },
                        rawAudio: { type: rawAudio.plugin_type, manifest: rawAudio.manifest },
                    };
                };
            "#,
            &json!({}),
        )
        .expect("load data model fixture");
        plugin.enable().expect("enable data model fixture");
        let result = plugin
            .call_source("models", &[])
            .expect("instantiate data models");
        assert_eq!(
            plugin
                .value_to_json(&result)
                .expect("serialize data models"),
            json!({
                "contentThumbnails": 0, "playlistVideoCount": -1,
                "nullPlaybackDateIsUndefined": true,
                "video": {
                    "contentType": 1,
                    "id": { "platform": "", "claimType": 0, "claimFieldType": -1 },
                    "name": "", "thumbnails": { "sources": [] }, "datetime": 0, "url": "",
                    "plugin_type": "PlatformVideo", "duration": -1, "viewCount": -1,
                    "playbackTime": 12, "playbackDate": 34, "isLive": false, "isShort": true,
                },
                "source": {
                    "plugin_type": "VideoUrlSource", "width": 0, "height": 0,
                    "container": "", "codec": "", "name": "", "bitrate": 0, "duration": 0,
                    "language": "en", "original": true,
                },
                "raid": {
                    "type": 100, "targetUrl": "url", "targetName": "name",
                    "targetThumbnail": "thumbnail", "isOutgoing": false,
                },
                "currentSubtitleCount": 0, "currentLiveType": "HLSSource", "legacySubtitle": "legacy",
                "filterError": {
                    "scriptException": true, "pluginType": "ScriptException",
                    "message": "No name for filter group",
                },
                "type": "SHORTS", "language": "Unknown",
                "web": { "type": "PlatformWebDetails", "contentType": 7, "html": "<p>web</p>" },
                "article": { "type": "PlatformArticleDetails", "segmentType": 3 },
                "drm": {
                    "type": "DashWidevineSource", "language": "en", "original": true,
                    "licenseUri": "license", "certificate": "cert",
                },
                "raw": { "type": "DashRawSource", "language": "Unknown" },
                "ump": { "type": "UMPSource", "clientName": 1, "formats": 0 },
                "rawAudio": { "type": "DashRawAudioSource", "manifest": null },
            })
        );
    }

    #[test]
    fn installs_old_and_current_grayjay_models_before_plugin_script() {
        let mut plugin = PluginRuntime::load(
            "models",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.models = function () {
                    const id = new PlatformID("video", "v1", "plugin", 2, 1);
                    const oldVideo = new PlatformVideo({
                        id: id, name: "old shape", uploadDate: 10,
                        duration: 12, viewCount: 3, isLive: false,
                    });
                    const oldDetails = new PlatformVideoDetails({
                        id: id, name: "old detail shape", uploadDate: 11,
                        live: [{ name: "legacy captions" }],
                    });
                    const video = new PlatformVideoDetails({
                        id: id, name: "current shape", datetime: 20,
                        video: new UnMuxVideoSourceDescriptor(
                            [new YTVideoSource({ url: "video", itagId: 7 })],
                            [new YTAudioSource({ url: "audio", audioChannels: 2 })]
                        ),
                        subtitles: [{ name: "English", url: "captions.vtt" }],
                        rating: new RatingLikesDislikes(4, 1),
                    });
                    const post = new PlatformPostDetails({
                        id: id, name: "post", images: ["image"], content: "text",
                    });
                    const nested = new PlatformNestedMediaContent({
                        id: id, name: "nested", contentUrl: "https://example.test/watch",
                        contentThumbnails: new Thumbnails([new Thumbnail("thumb", 720)]),
                    });
                    const channel = new PlatformChannel({
                        id: "channel", name: "author", links: { website: "https://example.test" },
                    });
                    const comment = new Comment({ message: "hello", context: { token: 1 } });
                    const pager = new LiveEventPager([new LiveEventDonation(5, "name", "thanks")], true, {});
                    const filters = new ResultCapabilities(["video"], ["recent"], [
                        new FilterGroup("Date", [new FilterCapability("Today", "today", "today")], false, "date"),
                    ]);
                    return {
                        idValue: id.value, claimType: id.claimType, claimFieldType: id.claimFieldType,
                        oldUploadDate: oldVideo.datetime, oldDetailDate: oldDetails.datetime,
                        oldSubtitle: oldDetails.subtitles[0].name, videoType: video.plugin_type,
                        videoBasePrototype: video instanceof PlatformVideo,
                        rangeType: video.video.videoSources[0].plugin_type,
                        rangeItag: video.video.videoSources[0].itagId,
                        audioChannels: video.video.audioSources[0].audioChannels,
                        subtitleName: video.subtitles[0].name,
                        ratingType: video.rating.type,
                        postType: post.plugin_type, postContent: post.content,
                        nestedType: nested.contentType, nestedUrl: nested.contentUrl,
                        channelLinks: channel.links, commentType: comment.plugin_type,
                        commentDefaultRating: comment.rating.type,
                        pagerHasMore: pager.hasMorePagers(), pagerRequest: pager.nextRequest,
                        pagerReturnsLiveEventPager: pager.nextPage() instanceof LiveEventPager,
                        eventType: pager.results[0].type,
                        filterId: filters.filters[0].id,
                        prototypes: {
                            video: video instanceof PlatformVideoDetails,
                            comment: comment instanceof PlatformComment,
                            channel: channel instanceof PlatformChannel,
                        },
                    };
                };
            "#,
            &json!({ "id": "kept", "name": "fixture" }),
        )
        .expect("load plugin after installing models");
        plugin.enable().expect("enable model fixture");
        let result = plugin
            .call_source("models", &[])
            .expect("instantiate Grayjay models");
        assert_eq!(
            plugin.value_to_json(&result).expect("serialize models"),
            json!({
                "idValue": "v1", "claimType": 2, "claimFieldType": 1,
                "oldUploadDate": 10, "oldDetailDate": 11, "oldSubtitle": "legacy captions",
                "videoType": "PlatformVideoDetails",
                "videoBasePrototype": true, "rangeType": "VideoUrlRangeSource", "rangeItag": 7,
                "audioChannels": 2, "subtitleName": "English", "ratingType": 2,
                "postType": "PlatformPostDetails", "postContent": "text",
                "nestedType": 11, "nestedUrl": "https://example.test/watch",
                "channelLinks": { "website": "https://example.test" },
                "commentType": "Comment", "commentDefaultRating": 1,
                "pagerHasMore": true, "pagerRequest": 4000, "pagerReturnsLiveEventPager": true,
                "eventType": 5,
                "filterId": "date",
                "prototypes": { "video": true, "comment": true, "channel": true },
            })
        );
    }
}
