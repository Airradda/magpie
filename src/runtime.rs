//! Grayjay plugin execution on a standalone QuickJS host.
//!
//! This module owns no GPUI or browser types. Code that needs UI or WebView work
//! must cross an application-defined message boundary before it reaches either
//! system.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    marker::PhantomData,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use rquickjs::{
    Context, Ctx, Error as QuickJsError, Exception, FromJs, Function, IntoJs, Object, Persistent,
    Runtime, Value, function::Args,
};
use serde_json::Value as JsonValue;
use thiserror::Error;

use crate::domparser;
use crate::utilities::{DiscardPluginLogSink, PluginLogSink};

static NEXT_RUNTIME_ID: AtomicU64 = AtomicU64::new(1);

// Detailed stale-handle diagnostics must not grow with a plugin's lifetime.
const MAX_RETIRED_HANDLES: usize = 1024;

/// The default maximum idle time for an opaque JavaScript handle.
pub const DEFAULT_HANDLE_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Supplies monotonic time for JavaScript handle expiry.
///
/// Implementations must not move backwards. `PluginRuntime::load` uses an
/// `Instant`-backed clock. Tests and hosts that own a monotonic event loop can
/// provide their own clock through [`PluginRuntime::load_with_handle_policy`].
pub trait HandleClock {
    /// Return the current monotonic time relative to an arbitrary origin.
    fn now(&self) -> Duration;
}

/// Installs a host package into a plugin's QuickJS global object before its
/// script runs.
///
/// Packages own their own native state. They must not retain QuickJS values
/// after [`Self::install`] returns.
pub trait PluginPackage {
    /// Install package globals for the host-supplied plugin identity.
    fn install<'js>(&self, plugin_id: &str, ctx: &Ctx<'js>) -> Result<(), QuickJsError>;
}

#[derive(Debug)]
struct MonotonicHandleClock {
    started_at: Instant,
}

impl Default for MonotonicHandleClock {
    fn default() -> Self {
        Self {
            started_at: Instant::now(),
        }
    }
}

impl HandleClock for MonotonicHandleClock {
    fn now(&self) -> Duration {
        self.started_at.elapsed()
    }
}

/// Expiry policy for opaque JavaScript handles.
///
/// An active handle expires after this much time without a successful lookup or
/// method call. Creating a handle also runs cleanup for every expired handle in
/// the plugin runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandlePolicy {
    /// Maximum time a handle may remain unused before its QuickJS value drops.
    pub idle_timeout: Duration,
}

impl Default for HandlePolicy {
    fn default() -> Self {
        Self {
            idle_timeout: DEFAULT_HANDLE_IDLE_TIMEOUT,
        }
    }
}

/// An opaque identifier for a JavaScript value in one plugin runtime.
///
/// This identifier does not borrow or retain the runtime. It is only useful
/// with the runtime that created it. Runtime IDs and never-reused local IDs
/// prevent a stale handle from selecting a later value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PluginHandle {
    runtime_id: u64,
    local_id: u64,
}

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
    #[error("plugin {plugin_id} requires the dedicated lifecycle API for {method}")]
    LifecycleMethod { plugin_id: String, method: String },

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

    #[error(
        "plugin {plugin_id} received a JavaScript handle from runtime {actual_runtime}, expected runtime {expected_runtime}"
    )]
    WrongHandleRuntime {
        expected_runtime: u64,
        actual_runtime: u64,
        plugin_id: String,
    },

    #[error("plugin {plugin_id} does not know this JavaScript handle")]
    UnknownHandle { plugin_id: String },

    #[error("plugin {plugin_id} already disposed this JavaScript handle")]
    DisposedHandle { plugin_id: String },

    #[error("plugin {plugin_id} expired this JavaScript handle")]
    ExpiredHandle { plugin_id: String },

    #[error("plugin {plugin_id} cannot allocate another JavaScript handle")]
    HandleIdExhausted { plugin_id: String },

    #[error("plugin {plugin_id} requires a non-zero JavaScript handle idle timeout")]
    InvalidHandleTimeout { plugin_id: String },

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
    handles: RefCell<HandleRegistry>,
    source: Persistent<Value<'static>>,
    config: Persistent<Value<'static>>,
    handle_policy: HandlePolicy,
    handle_clock: Box<dyn HandleClock>,
    context: Context,
    runtime: Runtime,
}

/// QuickJS values owned by opaque host handles.
///
/// Only active values participate in expiry scans. A bounded retirement history
/// provides recent disposal/expiry errors; never-reused IDs reject older ones.
struct HandleRegistry {
    next_id: u64,
    entries: BTreeMap<u64, HandleEntry>,
    retired: BTreeMap<u64, HandleLookupError>,
    retirement_order: VecDeque<u64>,
}

struct HandleEntry {
    value: Persistent<Value<'static>>,
    last_access: Duration,
}

impl Default for HandleRegistry {
    fn default() -> Self {
        Self {
            next_id: 1,
            entries: BTreeMap::new(),
            retired: BTreeMap::new(),
            retirement_order: VecDeque::new(),
        }
    }
}

impl HandleRegistry {
    fn expire(&mut self, now: Duration, idle_timeout: Duration) -> usize {
        let expired: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| now.saturating_sub(entry.last_access) >= idle_timeout)
            .map(|(&local_id, _)| local_id)
            .collect();
        for &local_id in &expired {
            self.entries.remove(&local_id);
            self.retire(local_id, HandleLookupError::Expired);
        }
        expired.len()
    }

    fn insert(&mut self, value: Persistent<Value<'static>>, now: Duration) -> Option<u64> {
        let local_id = self.next_id;
        self.next_id = self.next_id.checked_add(1)?;
        self.entries.insert(
            local_id,
            HandleEntry {
                value,
                last_access: now,
            },
        );
        Some(local_id)
    }

    fn lookup(&self, local_id: u64) -> Result<Persistent<Value<'static>>, HandleLookupError> {
        match self.entries.get(&local_id) {
            Some(entry) => Ok(entry.value.clone()),
            None => Err(self.missing(local_id)),
        }
    }

    fn touch(&mut self, local_id: u64, now: Duration) -> Result<(), HandleLookupError> {
        match self.entries.get_mut(&local_id) {
            Some(entry) => {
                entry.last_access = now;
                Ok(())
            }
            None => Err(self.missing(local_id)),
        }
    }

    fn dispose(&mut self, local_id: u64) -> Result<(), HandleLookupError> {
        match self.entries.remove(&local_id) {
            Some(_) => {
                self.retire(local_id, HandleLookupError::Disposed);
                Ok(())
            }
            None => Err(self.missing(local_id)),
        }
    }

    fn retire(&mut self, local_id: u64, reason: HandleLookupError) {
        self.retired.insert(local_id, reason);
        self.retirement_order.push_back(local_id);
        if self.retirement_order.len() > MAX_RETIRED_HANDLES {
            let oldest = self.retirement_order.pop_front().expect("retired handle");
            self.retired.remove(&oldest);
        }
    }

    fn missing(&self, local_id: u64) -> HandleLookupError {
        self.retired
            .get(&local_id)
            .copied()
            .unwrap_or(HandleLookupError::Unknown)
    }
}

#[derive(Clone, Copy)]
enum HandleLookupError {
    Unknown,
    Disposed,
    Expired,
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
        Self::load_with_packages(plugin_id, script, config, &[])
    }

    /// Create a plugin runtime after installing the supplied host packages.
    ///
    /// Packages are installed before the plugin script, matching Grayjay's
    /// package globals. The ordinary [`Self::load`] path installs no packages
    /// and keeps its existing behavior.
    pub fn load_with_packages(
        plugin_id: impl Into<String>,
        script: &str,
        config: &JsonValue,
        packages: &[&dyn PluginPackage],
    ) -> Result<Self, PluginError> {
        Self::load_with_handle_policy_and_packages(
            plugin_id,
            script,
            config,
            HandlePolicy::default(),
            MonotonicHandleClock::default(),
            packages,
        )
    }

    /// Create a plugin runtime with an explicit destination for plugin logs.
    ///
    /// Logging is opt-in because plugin messages can contain request URLs,
    /// response fragments, and authentication state. The regular constructors
    /// use a discard sink.
    pub fn load_with_log_sink(
        plugin_id: impl Into<String>,
        script: &str,
        config: &JsonValue,
        log_sink: Rc<dyn PluginLogSink>,
    ) -> Result<Self, PluginError> {
        Self::load_with_handle_policy_and_log_sink(
            plugin_id,
            script,
            config,
            HandlePolicy::default(),
            MonotonicHandleClock::default(),
            log_sink,
        )
    }

    /// Create a plugin runtime with an explicit opaque-handle expiry policy.
    ///
    /// `clock` must be monotonic and must not retain the returned runtime. This
    /// keeps opaque IDs independent of host ownership and prevents a host-side
    /// reference cycle. An idle timeout of zero is rejected.
    pub fn load_with_handle_policy(
        plugin_id: impl Into<String>,
        script: &str,
        config: &JsonValue,
        handle_policy: HandlePolicy,
        handle_clock: impl HandleClock + 'static,
    ) -> Result<Self, PluginError> {
        Self::load_with_handle_policy_and_log_sink(
            plugin_id,
            script,
            config,
            handle_policy,
            handle_clock,
            Rc::new(DiscardPluginLogSink),
        )
    }

    /// Create a plugin runtime with an explicit handle policy and host packages.
    pub fn load_with_handle_policy_and_packages(
        plugin_id: impl Into<String>,
        script: &str,
        config: &JsonValue,
        handle_policy: HandlePolicy,
        handle_clock: impl HandleClock + 'static,
        packages: &[&dyn PluginPackage],
    ) -> Result<Self, PluginError> {
        Self::load_internal(
            plugin_id,
            script,
            config,
            handle_policy,
            handle_clock,
            Rc::new(DiscardPluginLogSink),
            packages,
        )
    }

    /// Create a plugin runtime with explicit handle and logging policies.
    ///
    /// The sink is retained only by callbacks in this plugin's QuickJS context.
    /// It is never shared with another plugin runtime.
    pub fn load_with_handle_policy_and_log_sink(
        plugin_id: impl Into<String>,
        script: &str,
        config: &JsonValue,
        handle_policy: HandlePolicy,
        handle_clock: impl HandleClock + 'static,
        log_sink: Rc<dyn PluginLogSink>,
    ) -> Result<Self, PluginError> {
        Self::load_internal(
            plugin_id,
            script,
            config,
            handle_policy,
            handle_clock,
            log_sink,
            &[],
        )
    }

    fn load_internal(
        plugin_id: impl Into<String>,
        script: &str,
        config: &JsonValue,
        handle_policy: HandlePolicy,
        handle_clock: impl HandleClock + 'static,
        log_sink: Rc<dyn PluginLogSink>,
        packages: &[&dyn PluginPackage],
    ) -> Result<Self, PluginError> {
        let plugin_id = plugin_id.into();
        if handle_policy.idle_timeout.is_zero() {
            return Err(PluginError::InvalidHandleTimeout { plugin_id });
        }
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
        let requests_utilities = crate::utilities::requested_by(config);

        let (source, config) = context.with(|ctx| {
            let result = (|| {
                let globals = ctx.globals();
                let source = Object::new(ctx.clone())?;
                let config = ctx.json_parse(config_json.as_str())?;

                ctx.eval::<(), _>(include_str!("models/grayjay.js"))?;
                crate::utilities::install_host_helpers(
                    &ctx,
                    &globals,
                    plugin_id.clone(),
                    log_sink.clone(),
                )?;
                if requests_utilities {
                    crate::utilities::install_utility(&ctx, &globals)?;
                }
                globals.set("source", source)?;
                globals.set("config", config.clone())?;
                domparser::install(&ctx)?;
                for package in packages {
                    package.install(&plugin_id, &ctx)?;
                }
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
                handles: RefCell::new(HandleRegistry::default()),
                source,
                config,
                handle_policy,
                handle_clock: Box::new(handle_clock),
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
        self.invoke(
            "source.enable",
            &self.host.source,
            "enable",
            None,
            &arguments,
        )?;
        self.host.state.set(PluginState::Enabled);
        Ok(())
    }

    /// Call `source.disable()`.
    ///
    /// If the callback fails, the runtime remains enabled and the caller can retry.
    pub fn disable(&mut self) -> Result<(), PluginError> {
        self.require_enabled()?;
        self.invoke("source.disable", &self.host.source, "disable", None, &[])?;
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

    /// Store a returned JavaScript value behind an opaque host-owned handle.
    ///
    /// The registry clones the engine-owned `Persistent` value. No JSON
    /// conversion occurs, so methods, object identity, and mutations survive
    /// later host calls and garbage collection. The returned ID does not borrow
    /// this runtime and therefore can be kept by independent host requests.
    pub fn create_handle(&self, value: &PluginValue<'_>) -> Result<PluginHandle, PluginError> {
        self.check_value(value)?;
        let now = self.host.handle_clock.now();
        let mut handles = self.host.handles.borrow_mut();
        handles.expire(now, self.host.handle_policy.idle_timeout);
        let local_id = handles.insert(value.value.clone(), now).ok_or_else(|| {
            PluginError::HandleIdExhausted {
                plugin_id: self.host.plugin_id.clone(),
            }
        })?;
        Ok(PluginHandle {
            runtime_id: self.host.runtime_id,
            local_id,
        })
    }

    /// Restore a value stored behind an opaque JavaScript handle.
    ///
    /// A successful lookup renews the handle's idle timeout. The returned
    /// [`PluginValue`] still borrows this runtime and must not outlive it.
    pub fn get_handle(&self, handle: PluginHandle) -> Result<PluginValue<'_>, PluginError> {
        let value = self.handle_value(handle)?;
        self.touch_handle(handle)?;
        Ok(self.retained(value))
    }

    /// Call a method with the retained object as JavaScript `this`.
    ///
    /// This is the request-oriented counterpart to [`Self::call_method`]. It
    /// renews the handle timeout without requiring a caller to hold a borrowed
    /// [`PluginValue`] between requests.
    pub fn call_handle<'runtime>(
        &'runtime self,
        handle: PluginHandle,
        method: &str,
        arguments: &[PluginValue<'runtime>],
    ) -> Result<PluginValue<'runtime>, PluginError> {
        self.require_enabled()?;
        let receiver = self.handle_value(handle)?;
        let arguments = self.arguments(arguments)?;
        let value = self.invoke(method, &receiver, method, None, &arguments)?;
        self.touch_handle(handle)?;
        Ok(self.retained(value))
    }

    /// Dispose a handle and immediately release its engine-owned value.
    ///
    /// Disposal does not run JavaScript. IDs are never reused. The last 1024
    /// retired handles keep a detailed disposal/expiry error; older IDs return
    /// an unknown-handle error and cannot select another value.
    pub fn dispose_handle(&self, handle: PluginHandle) -> Result<(), PluginError> {
        self.check_handle_runtime(handle)?;
        self.host
            .handles
            .borrow_mut()
            .dispose(handle.local_id)
            .map_err(|error| self.handle_lookup_error(error))
    }

    /// Release every idle handle whose timeout has elapsed.
    ///
    /// Hosts can call this at deterministic request or timer boundaries. Normal
    /// create and lookup operations also run this cleanup.
    pub fn cleanup_expired_handles(&self) -> usize {
        let now = self.host.handle_clock.now();
        self.host
            .handles
            .borrow_mut()
            .expire(now, self.host.handle_policy.idle_timeout)
    }

    /// Call an enabled `source` method with retained JavaScript arguments.
    pub fn call_source<'runtime>(
        &'runtime self,
        method: &str,
        arguments: &[PluginValue<'runtime>],
    ) -> Result<PluginValue<'runtime>, PluginError> {
        self.require_enabled()?;
        let arguments = self.arguments(arguments)?;
        if matches!(method, "enable" | "disable") {
            return Err(PluginError::LifecycleMethod {
                plugin_id: self.host.plugin_id.clone(),
                method: method.to_owned(),
            });
        }
        let alias = match method {
            "getVideoDetails" => Some("getContentDetails"),
            "getContentDetails" => Some("getVideoDetails"),
            "getChannelVideos" => Some("getChannelContents"),
            "getChannelContents" => Some("getChannelVideos"),
            _ => None,
        };
        let value = self.invoke(
            &format!("source.{method}"),
            &self.host.source,
            method,
            alias,
            &arguments,
        )?;
        Ok(self.retained(value))
    }

    /// Read a property without losing its prototype or callable members.
    /// Missing and null properties indicate an absent optional capability.
    pub fn property<'a>(
        &'a self,
        receiver: &PluginValue<'_>,
        name: &str,
    ) -> Result<Option<PluginValue<'a>>, PluginError> {
        self.require_enabled()?;
        self.check_value(receiver)?;
        self.host.context.with(|ctx| {
            let error = |e| Self::quickjs_error(&ctx, self.plugin_id(), name, e);
            let value = receiver.value.clone().restore(&ctx).map_err(error)?;
            let object = Object::from_value(value).map_err(error)?;
            let member: Value<'_> = object.get(name).map_err(error)?;
            Ok((!member.is_null() && !member.is_undefined())
                .then(|| self.retained(Persistent::save(&ctx, member))))
        })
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
        let value = self.invoke(method, &receiver.value, method, None, &arguments)?;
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

    fn handle_value(
        &self,
        handle: PluginHandle,
    ) -> Result<Persistent<Value<'static>>, PluginError> {
        self.check_handle_runtime(handle)?;
        let now = self.host.handle_clock.now();
        let mut handles = self.host.handles.borrow_mut();
        handles.expire(now, self.host.handle_policy.idle_timeout);
        handles
            .lookup(handle.local_id)
            .map_err(|error| self.handle_lookup_error(error))
    }

    fn touch_handle(&self, handle: PluginHandle) -> Result<(), PluginError> {
        let now = self.host.handle_clock.now();
        self.host
            .handles
            .borrow_mut()
            .touch(handle.local_id, now)
            .map_err(|error| self.handle_lookup_error(error))
    }

    fn check_handle_runtime(&self, handle: PluginHandle) -> Result<(), PluginError> {
        if handle.runtime_id == self.host.runtime_id {
            Ok(())
        } else {
            Err(PluginError::WrongHandleRuntime {
                expected_runtime: self.host.runtime_id,
                actual_runtime: handle.runtime_id,
                plugin_id: self.host.plugin_id.clone(),
            })
        }
    }

    fn handle_lookup_error(&self, error: HandleLookupError) -> PluginError {
        match error {
            HandleLookupError::Unknown => PluginError::UnknownHandle {
                plugin_id: self.host.plugin_id.clone(),
            },
            HandleLookupError::Disposed => PluginError::DisposedHandle {
                plugin_id: self.host.plugin_id.clone(),
            },
            HandleLookupError::Expired => PluginError::ExpiredHandle {
                plugin_id: self.host.plugin_id.clone(),
            },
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
        alias: Option<&str>,
        arguments: &[Persistent<Value<'static>>],
    ) -> Result<Persistent<Value<'static>>, PluginError> {
        self.host.context.with(|ctx| {
            let receiver = receiver.clone().restore(&ctx).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
            })?;
            let receiver = Object::from_value(receiver).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
            })?;
            let mut candidate: Value<'_> = receiver.get(arguments_method).map_err(|error| {
                Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
            })?;
            if let Some(alias) = alias
                && !candidate.is_function()
            {
                let fallback: Value<'_> = receiver.get(alias).map_err(|error| {
                    Self::quickjs_error(&ctx, &self.host.plugin_id, operation, error)
                })?;
                if fallback.is_function() || candidate.is_null() || candidate.is_undefined() {
                    candidate = fallback;
                }
            }
            let function = Option::<Function<'_>>::from_js(&ctx, candidate).map_err(|error| {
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
    use std::{cell::Cell, rc::Rc, time::Duration};

    use serde_json::json;

    use super::{
        HandleClock, HandlePolicy, MAX_RETIRED_HANDLES, PluginError, PluginRuntime, PluginState,
    };

    #[test]
    fn source_aliases_preserve_arguments_receiver_and_requested_method() {
        let mut plugin = PluginRuntime::load(
            "aliases",
            r#"
                source.enable = function () {};
                source.getVideoDetails = false;
                source.getContentDetails = function (id) {
                    return { name: "content", id, receiver: this === source };
                };
                source.getChannelVideos = function (id) {
                    return { name: "videos", id, receiver: this === source };
                };
                source.addChannelContents = function () {
                    this.getChannelContents = function (id) {
                        if (id === "error") throw new Error("requested method failed");
                        return { name: "contents", id, receiver: this === source };
                    };
                };
            "#,
            &json!({}),
        )
        .expect("load alias fixture");
        plugin.enable().expect("enable alias fixture");
        let id = plugin.value_from_json(&json!("id-1")).expect("argument");
        let arguments = std::slice::from_ref(&id);

        for (requested, called) in [
            ("getVideoDetails", "content"),
            ("getChannelContents", "videos"),
        ] {
            let result = plugin.call_source(requested, arguments).expect("alias");
            assert_eq!(
                plugin.value_to_json(&result).unwrap(),
                json!({"name": called, "id": "id-1", "receiver": true})
            );
        }

        plugin.call_source("addChannelContents", &[]).unwrap();
        let result = plugin.call_source("getChannelContents", arguments).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({"name": "contents", "id": "id-1", "receiver": true})
        );

        let error = plugin.value_from_json(&json!("error")).unwrap();
        let result = plugin.call_source("getChannelContents", &[error]);
        assert!(
            matches!(result, Err(PluginError::JavaScript { message, .. })
            if message == "requested method failed")
        );
        assert!(matches!(
            plugin.call_source("unimplementedMethod", &[]),
            Err(PluginError::MissingMethod { method, .. }) if method == "unimplementedMethod"
        ));
    }

    #[derive(Clone)]
    struct ManualClock(Rc<Cell<Duration>>);

    impl ManualClock {
        fn new() -> Self {
            Self(Rc::new(Cell::new(Duration::ZERO)))
        }

        fn advance(&self, duration: Duration) {
            self.0.set(self.0.get() + duration);
        }
    }

    impl HandleClock for ManualClock {
        fn now(&self) -> Duration {
            self.0.get()
        }
    }

    fn load_with_manual_clock(clock: ManualClock) -> PluginRuntime {
        PluginRuntime::load_with_handle_policy(
            "handles",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.makePager = function (initial) {
                    const pager = {
                        total: initial,
                        next: function (increment) {
                            this.total += increment;
                            return { total: this.total, same: this === pager };
                        },
                        explode: function () { throw new Error("handle method failed"); }
                    };
                    return pager;
                };
            "#,
            &json!({}),
            HandlePolicy {
                idle_timeout: Duration::from_secs(10),
            },
            clock,
        )
        .expect("load handle fixture")
    }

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
    fn grants_utilities_only_when_the_plugin_configuration_requests_them() {
        let script = r#"
            source.enable = function () {};
            source.disable = function () {};
            source.describeUtility = function () {
                return {
                    utility: typeof utility,
                    bridgeLog: typeof bridge.log,
                    encoded: typeof utility === "object" ? utility.toBase64([10, 2, 1, 1]) : null,
                };
            };
        "#;
        let mut requested = PluginRuntime::load(
            "requested-utilities",
            script,
            &json!({ "packages": ["Utilities"] }),
        )
        .expect("load utility fixture");
        requested.enable().expect("enable utility fixture");
        let description = requested
            .call_source("describeUtility", &[])
            .expect("describe requested utility package");
        assert_eq!(
            requested
                .value_to_json(&description)
                .expect("serialize result"),
            json!({ "utility": "object", "bridgeLog": "function", "encoded": "CgIBAQ" })
        );

        let mut omitted = PluginRuntime::load("omitted-utilities", script, &json!({}))
            .expect("load omitted utility fixture");
        omitted.enable().expect("enable omitted utility fixture");
        let description = omitted
            .call_source("describeUtility", &[])
            .expect("describe omitted utility package");
        assert_eq!(
            omitted
                .value_to_json(&description)
                .expect("serialize result"),
            json!({ "utility": "undefined", "bridgeLog": "function", "encoded": null })
        );
    }

    #[test]
    fn generic_dispatch_cannot_change_lifecycle() {
        let mut plugin = PluginRuntime::load(
            "lifecycle",
            r#"
            let events = [];
            source.enable = () => events.push("enabled");
            source.disable = () => events.push("disabled");
            source.events = () => events;
        "#,
            &json!({}),
        )
        .unwrap();
        plugin.enable().unwrap();
        for method in ["disable", "enable"] {
            assert!(matches!(
                plugin.call_source(method, &[]),
                Err(PluginError::LifecycleMethod { .. })
            ));
            assert_eq!(plugin.state(), PluginState::Enabled);
        }
        plugin.disable().unwrap();
        plugin.enable().unwrap();
        let events = plugin.call_source("events", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&events).unwrap(),
            json!(["enabled", "disabled", "enabled"])
        );
    }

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
    fn settings_and_globals_are_private_to_each_runtime() {
        let script = r#"
            source.enable = function (_, settings) { globalThis.privateSetting = settings.secret; };
            source.read = function () { return globalThis.privateSetting; };
        "#;
        let mut left = PluginRuntime::load("left", script, &json!({})).unwrap();
        let mut right = PluginRuntime::load("right", script, &json!({})).unwrap();
        left.enable_with_state(&json!({"secret": "left"}), None)
            .unwrap();
        right
            .enable_with_state(&json!({"secret": "right"}), None)
            .unwrap();
        let value = left.call_source("read", &[]).unwrap();
        assert_eq!(left.value_to_json(&value).unwrap(), json!("left"));
        let value = right.call_source("read", &[]).unwrap();
        assert_eq!(right.value_to_json(&value).unwrap(), json!("right"));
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
    fn handles_preserve_identity_this_binding_and_mutation_across_requests() {
        let clock = ManualClock::new();
        let mut plugin = load_with_manual_clock(clock.clone());
        plugin.enable().expect("enable fixture");
        let initial = plugin
            .value_from_json(&json!(3))
            .expect("create initial value");
        let pager = plugin
            .call_source("makePager", &[initial])
            .expect("make pager");
        let handle = plugin.create_handle(&pager).expect("create handle");
        drop(pager);

        plugin.collect_garbage();
        let increment = plugin.value_from_json(&json!(2)).expect("create increment");
        let result = plugin
            .call_handle(handle, "next", &[increment])
            .expect("call pager through handle");
        assert_eq!(
            plugin.value_to_json(&result).expect("serialize result"),
            json!({ "total": 5, "same": true })
        );

        // A second request restores the same JavaScript object after GC.
        drop(result);
        plugin.collect_garbage();
        let increment = plugin.value_from_json(&json!(4)).expect("create increment");
        let result = plugin
            .call_handle(handle, "next", &[increment])
            .expect("call pager a second time");
        assert_eq!(
            plugin.value_to_json(&result).expect("serialize result"),
            json!({ "total": 9, "same": true })
        );
    }

    #[test]
    fn successful_handle_access_renews_idle_timeout_but_errors_do_not() {
        let clock = ManualClock::new();
        let mut plugin = load_with_manual_clock(clock.clone());
        plugin.enable().expect("enable fixture");
        let initial = plugin.value_from_json(&json!(1)).expect("initial value");
        let pager = plugin.call_source("makePager", &[initial]).expect("pager");
        let handle = plugin.create_handle(&pager).expect("handle");
        drop(pager);

        clock.advance(Duration::from_secs(8));
        drop(
            plugin
                .get_handle(handle)
                .expect("lookup renews at eight seconds"),
        );
        clock.advance(Duration::from_secs(8));
        let increment = plugin.value_from_json(&json!(2)).expect("increment");
        drop(
            plugin
                .call_handle(handle, "next", &[increment])
                .expect("call renews at sixteen seconds"),
        );
        clock.advance(Duration::from_secs(8));
        assert!(matches!(
            plugin.call_handle(handle, "explode", &[]),
            Err(PluginError::JavaScript { .. })
        ));
        clock.advance(Duration::from_secs(2));
        assert!(matches!(
            plugin.get_handle(handle),
            Err(PluginError::ExpiredHandle { .. })
        ));
    }

    #[test]
    fn handles_reject_disposal_expiry_and_cross_plugin_access() {
        let clock = ManualClock::new();
        let mut plugin = load_with_manual_clock(clock.clone());
        plugin.enable().expect("enable fixture");
        let initial = plugin
            .value_from_json(&json!(1))
            .expect("create initial value");
        let pager = plugin
            .call_source("makePager", &[initial])
            .expect("make pager");
        let disposed = plugin.create_handle(&pager).expect("create handle");
        plugin.dispose_handle(disposed).expect("dispose handle");
        assert!(matches!(
            plugin.get_handle(disposed),
            Err(PluginError::DisposedHandle { .. })
        ));
        assert!(matches!(
            plugin.dispose_handle(disposed),
            Err(PluginError::DisposedHandle { .. })
        ));

        let expiring = plugin.create_handle(&pager).expect("create handle");
        clock.advance(Duration::from_secs(10));
        assert_eq!(plugin.cleanup_expired_handles(), 1);
        assert!(matches!(
            plugin.get_handle(expiring),
            Err(PluginError::ExpiredHandle { .. })
        ));

        let mut other = load_with_manual_clock(ManualClock::new());
        other.enable().expect("enable other fixture");
        assert!(matches!(
            other.get_handle(expiring),
            Err(PluginError::WrongHandleRuntime { .. })
        ));
    }

    #[test]
    fn handle_method_exceptions_keep_javascript_context() {
        let clock = ManualClock::new();
        let mut plugin = load_with_manual_clock(clock.clone());
        plugin.enable().expect("enable fixture");
        let initial = plugin
            .value_from_json(&json!(1))
            .expect("create initial value");
        let pager = plugin
            .call_source("makePager", &[initial])
            .expect("make pager");
        let handle = plugin.create_handle(&pager).expect("create handle");

        let error = match plugin.call_handle(handle, "explode", &[]) {
            Ok(_) => panic!("handle exception should surface"),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains("plugin handles failed while explode: handle method failed")
        );
        clock.advance(Duration::from_secs(10));
        assert_eq!(plugin.cleanup_expired_handles(), 1);
        assert!(matches!(
            plugin.get_handle(handle),
            Err(PluginError::ExpiredHandle { .. })
        ));
    }

    #[test]
    fn handle_ids_cannot_reach_a_replacement_runtime_after_teardown() {
        let handle = {
            let mut plugin = load_with_manual_clock(ManualClock::new());
            plugin.enable().expect("enable fixture");
            let pager = {
                let initial = plugin
                    .value_from_json(&json!(1))
                    .expect("create initial value");
                plugin
                    .call_source("makePager", &[initial])
                    .expect("make pager")
            };
            let handle = plugin.create_handle(&pager).expect("create handle");
            drop(pager);
            // Only the registry retains a QuickJS value when teardown starts.
            plugin.unload().expect("unload fixture");
            handle
        };

        let replacement = load_with_manual_clock(ManualClock::new());
        assert!(matches!(
            replacement.get_handle(handle),
            Err(PluginError::WrongHandleRuntime { .. })
        ));
    }

    #[test]
    fn disposed_handle_churn_keeps_registry_storage_bounded() {
        let mut plugin = load_with_manual_clock(ManualClock::new());
        plugin.enable().expect("enable fixture");
        let value = plugin
            .value_from_json(&json!({ "kept": true }))
            .expect("value");
        let live = plugin.create_handle(&value).expect("live handle");
        let first = plugin.create_handle(&value).expect("first retired handle");
        plugin.dispose_handle(first).expect("dispose first");

        for _ in 0..4096 {
            let handle = plugin.create_handle(&value).expect("transient handle");
            plugin.dispose_handle(handle).expect("dispose transient");
        }

        assert_eq!(plugin.host.handles.borrow().entries.len(), 1);
        assert_eq!(
            plugin.host.handles.borrow().retired.len(),
            MAX_RETIRED_HANDLES
        );
        assert_eq!(
            plugin.host.handles.borrow().retirement_order.len(),
            MAX_RETIRED_HANDLES
        );
        assert!(matches!(
            plugin.get_handle(first),
            Err(PluginError::UnknownHandle { .. })
        ));
        let restored = plugin.get_handle(live).expect("live value survives churn");
        assert_eq!(
            plugin.value_to_json(&restored).expect("plain value"),
            json!({ "kept": true })
        );
    }

    #[test]
    fn expired_handle_churn_removes_values_from_future_expiry_scans() {
        let clock = ManualClock::new();
        let mut plugin = load_with_manual_clock(clock.clone());
        plugin.enable().expect("enable fixture");
        let value = plugin.value_from_json(&json!(7)).expect("value");
        let first = plugin.create_handle(&value).expect("first handle");
        clock.advance(Duration::from_secs(10));
        assert_eq!(plugin.cleanup_expired_handles(), 1);

        for _ in 0..4096 {
            let handle = plugin.create_handle(&value).expect("transient handle");
            clock.advance(Duration::from_secs(10));
            assert_eq!(plugin.cleanup_expired_handles(), 1);
            assert!(matches!(
                plugin.get_handle(handle),
                Err(PluginError::ExpiredHandle { .. })
            ));
        }

        assert_eq!(plugin.host.handles.borrow().entries.len(), 0);
        assert_eq!(
            plugin.host.handles.borrow().retired.len(),
            MAX_RETIRED_HANDLES
        );
        assert_eq!(
            plugin.host.handles.borrow().retirement_order.len(),
            MAX_RETIRED_HANDLES
        );
        assert!(matches!(
            plugin.get_handle(first),
            Err(PluginError::UnknownHandle { .. })
        ));
        let replacement = plugin.create_handle(&value).expect("new handle");
        assert_ne!(first, replacement);
        assert!(plugin.get_handle(first).is_err());
        assert!(plugin.get_handle(replacement).is_ok());
    }

    #[test]
    fn rejects_a_zero_handle_timeout() {
        let result = PluginRuntime::load_with_handle_policy(
            "zero-timeout",
            "",
            &json!({}),
            HandlePolicy {
                idle_timeout: Duration::ZERO,
            },
            ManualClock::new(),
        );
        let error = match result {
            Ok(_) => panic!("zero timeout is ambiguous for host requests"),
            Err(error) => error,
        };
        assert!(matches!(error, PluginError::InvalidHandleTimeout { .. }));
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
        let comment_handle = plugin.create_handle(&comment).expect("retain model handle");
        drop(comment);
        plugin.collect_garbage();
        let increment = plugin.value_from_json(&json!(3)).expect("create increment");
        let comment = plugin
            .call_handle(comment_handle, "getReplies", &[increment])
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
        let details_handle = plugin
            .create_handle(&details)
            .expect("retain details handle");
        drop(details);
        plugin.collect_garbage();
        let details = plugin
            .call_handle(details_handle, "getContentRecommendations", &[])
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
