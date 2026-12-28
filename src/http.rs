//! Grayjay's synchronous `Http` package for plugin scripts.
//!
//! The package runs `wreq` on a private worker thread. QuickJS keeps the
//! synchronous API used by Grayjay plugins, while callers already running in
//! Tokio do not nest a runtime. Every installed runtime has separate credential,
//! cookie and custom-client state, even when a host reuses the package settings.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use futures_util::StreamExt;
use rquickjs::{Ctx, Exception, Function, TypedArray, Value};
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};
use url::Url;
use wreq::{Client, Method};

use crate::runtime::PluginPackage;

pub mod media;

/// Explicit per-plugin HTTP settings supplied by the application host.
///
/// An empty `allow_urls` list denies every network request. The application
/// must deliberately grant a plugin the host names it needs.
#[derive(Clone, Debug)]
pub struct HttpOptions {
    /// Grayjay `allowUrls` host patterns. Exact hosts and leading-dot suffixes
    /// are supported, for example `youtube.com` and `.googlevideo.com`.
    pub allow_urls: Vec<String>,
    /// Credentials captured by the host login flow. They never enter plugin JS.
    pub authentication: HttpAuthentication,
    /// Maximum redirects followed by one request.
    pub max_redirects: usize,
    /// Timeout applied to each individual redirect hop.
    pub request_timeout: Duration,
    /// Maximum decoded response bytes accepted per redirect hop.
    pub max_response_bytes: usize,
    /// Permit non-allowlisted response headers only without host authentication.
    pub allow_all_response_headers: bool,
}

impl HttpOptions {
    /// Start with the supplied Grayjay `allowUrls` entries and no credentials.
    pub fn new(allow_urls: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allow_urls: allow_urls.into_iter().map(Into::into).collect(),
            authentication: HttpAuthentication::default(),
            max_redirects: 10,
            request_timeout: Duration::from_secs(30),
            max_response_bytes: 16 * 1024 * 1024,
            allow_all_response_headers: false,
        }
    }
}

/// Auth material held by the host and scoped to matching domains.
#[derive(Clone, Debug, Default)]
pub struct HttpAuthentication {
    /// Header values grouped by the domain on which the login flow observed them.
    pub headers: BTreeMap<String, BTreeMap<String, String>>,
    /// Cookie name/value pairs grouped by their allowed domain.
    pub cookies: BTreeMap<String, BTreeMap<String, String>>,
}

/// Installs the ordinary Grayjay `http` global in one plugin runtime.
///
/// This is deliberately separate from optional `HttpImp`. It uses normal wreq
/// transport and never chooses a browser impersonation profile.
#[derive(Clone)]
pub struct HttpPackage {
    options: HttpOptions,
    plugin_id: String,
}

impl HttpPackage {
    /// Validate package settings. Each runtime installation starts a private worker.
    pub fn new(plugin_id: impl Into<String>, options: HttpOptions) -> Result<Self, HttpError> {
        let plugin_id = plugin_id.into();
        if plugin_id.trim().is_empty() {
            return Err(HttpError::InvalidOptions(
                "HTTP package needs a plugin ID".into(),
            ));
        }
        if options.request_timeout.is_zero() || options.max_response_bytes == 0 {
            return Err(HttpError::InvalidOptions(
                "HTTP timeout and response limit must be nonzero".to_owned(),
            ));
        }
        Ok(Self { options, plugin_id })
    }
}

impl PluginPackage for HttpPackage {
    fn install<'js>(&self, plugin_id: &str, ctx: &Ctx<'js>) -> rquickjs::Result<()> {
        if plugin_id != self.plugin_id {
            return Err(Exception::throw_message(
                ctx,
                "HTTP package belongs to another plugin",
            ));
        }
        let bridge = Arc::new(
            HttpBridge::start(self.options.clone())
                .map_err(|error| Exception::throw_message(ctx, &error.to_string()))?,
        );
        install_bridge(ctx, bridge)
    }
}

fn install_bridge<'js>(ctx: &Ctx<'js>, bridge: Arc<HttpBridge>) -> rquickjs::Result<()> {
    let call = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, input: String| -> rquickjs::Result<Value<'js>> {
            let reply = bridge
                .call(&input)
                .map_err(|error| Exception::throw_message(&ctx, &error))?;
            match reply {
                WorkerReply::Client(id) => {
                    let lease = ClientLease {
                        id,
                        sender: bridge.sender.clone(),
                    };
                    Ok(Function::new(ctx, move || lease.id())?.into_value())
                }
                WorkerReply::Json(metadata, body) => {
                    let json = serde_json::to_vec(&metadata)
                        .map_err(|e| Exception::throw_message(&ctx, &e.to_string()))?;
                    let result = ctx.json_parse(json)?;
                    if let Some(bytes) = body {
                        let object = result.as_object().ok_or_else(|| {
                            Exception::throw_message(&ctx, "invalid HTTP response")
                        })?;
                        object.set("body", TypedArray::<u8>::new(ctx.clone(), bytes)?)?;
                    }
                    Ok(result)
                }
            }
        },
    )?;
    ctx.globals().set("__magpieHttpCall", call)?;
    ctx.eval(HTTP_SHIM)
}

enum WorkerReply {
    Json(JsonValue, Option<Vec<u8>>),
    Client(u64),
}

// Every method closes over the same native ID function. A detached method
// keeps its client alive even after the wrapper itself is collected.
struct ClientLease {
    id: u64,
    sender: Sender<WorkerCall>,
}

impl ClientLease {
    fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for ClientLease {
    fn drop(&mut self) {
        // Finalizers must not wait on the worker. Shutdown also frees all clients.
        let _ = self.sender.send(WorkerCall::Release(self.id));
    }
}

/// Native failures reported to plugin JavaScript as `Error` messages.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("invalid HTTP settings: {0}")]
    InvalidOptions(String),
    #[error("could not start the HTTP worker: {0}")]
    WorkerStart(String),
}

struct HttpBridge {
    sender: Sender<WorkerCall>,
}

enum WorkerCall {
    Invoke {
        input: JsonValue,
        reply: Sender<Result<WorkerReply, String>>,
    },
    Release(u64),
}

impl HttpBridge {
    fn start(options: HttpOptions) -> Result<Self, HttpError> {
        let (sender, receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("magpie-plugin-http".to_owned())
            .spawn(move || worker_main(options, receiver, ready_sender))
            .map_err(|error| HttpError::WorkerStart(error.to_string()))?;
        ready_receiver
            .recv()
            .map_err(|error| HttpError::WorkerStart(error.to_string()))?
            .map_err(HttpError::WorkerStart)?;
        Ok(Self { sender })
    }

    fn call(&self, input: &str) -> Result<WorkerReply, String> {
        let input = serde_json::from_str(input)
            .map_err(|error| format!("invalid Http bridge request: {error}"))?;
        self.invoke(input)
    }

    fn invoke(&self, input: JsonValue) -> Result<WorkerReply, String> {
        let (reply, response) = mpsc::channel();
        self.sender
            .send(WorkerCall::Invoke { input, reply })
            .map_err(|_| "the HTTP worker has stopped".to_owned())?;
        response
            .recv()
            .map_err(|_| "the HTTP worker stopped before responding".to_owned())?
    }
}

fn worker_main(
    options: HttpOptions,
    receiver: Receiver<WorkerCall>,
    ready: mpsc::SyncSender<Result<(), String>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    let client = match Client::builder()
        .no_proxy()
        .redirect(wreq::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let mut worker = HttpWorker::new(options, client);
    while let Ok(call) = receiver.recv() {
        match call {
            WorkerCall::Invoke { input, reply } => {
                let result = worker.handle(input, &runtime);
                let _ = reply.send(result);
            }
            WorkerCall::Release(id) => {
                worker.clients.remove(&id);
            }
        }
    }
}

struct HttpWorker {
    options: HttpOptions,
    client: Client,
    clients: BTreeMap<u64, ClientState>,
    next_client_id: u64,
}

/// Secure-cookie protection must see every related domain in this client.
#[derive(Default)]
struct CookieJars(wreq::cookie::Jar);

impl Clone for CookieJars {
    fn clone(&self) -> Self {
        let copy = Self::default();
        for cookie in self.0.get_all() {
            if let Some(host) = cookie.host() {
                let origin = format!("https://{host}/");
                copy.0.add(cookie, origin.as_str());
            }
        }
        copy
    }
}

impl CookieJars {
    fn authenticated(options: &HttpOptions) -> Self {
        let mut jars = Self::default();
        for (domain, cookies) in &options.authentication.cookies {
            let host = domain.trim_start_matches('.');
            let Ok(origin) = Url::parse(&format!("https://{host}/")) else {
                continue;
            };
            for (name, value) in cookies {
                let header = if domain.starts_with('.') {
                    format!("{name}={value}; Domain={host}; Path=/; Secure")
                } else {
                    format!("{name}={value}; Path=/; Secure")
                };
                jars.add(&header, &origin, true);
            }
        }
        jars
    }

    fn add(&mut self, header: &str, origin: &Url, allow_new: bool) {
        use wreq::cookie::IntoCookie;
        let Some(cookie) = header.into_cookie() else {
            return;
        };
        let Some(origin_host) = origin.host_str() else {
            return;
        };
        let domain = cookie
            .domain()
            .unwrap_or(origin_host)
            .trim_start_matches('.')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let jar = &self.0;
        let effective_path = cookie
            .path()
            .filter(|path| path.starts_with('/'))
            .unwrap_or_else(|| {
                // Match the native jar's default path for missing or invalid attributes.
                match origin.path().rsplit_once('/') {
                    Some((parent, _)) if !parent.is_empty() => parent,
                    _ => "/",
                }
            });
        if allow_new
            || jar.get_all().any(|old| {
                old.host().is_some_and(|host| host.to_string() == domain)
                    && old.name() == cookie.name()
                    && old.path() == Some(effective_path)
                    && old.domain().is_none() == cookie.domain().is_none()
            })
        {
            // The native jar enforces Domain, host-only, Path, Secure and expiry.
            jar.add(cookie, origin.as_str());
        }
    }

    fn header(&self, url: &Url) -> String {
        let mut cookies: Vec<_> = self.0.matches(url.as_str()).collect();
        cookies.sort_by_key(|cookie| std::cmp::Reverse(cookie.path().unwrap_or("/").len()));
        cookies
            .into_iter()
            .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn clear(&mut self) {
        self.0 = Default::default();
    }
}

#[derive(Clone)]
struct ClientState {
    use_auth: bool,
    default_headers: BTreeMap<String, String>,
    cookies: CookieJars,
    apply_cookies: bool,
    update_cookies: bool,
    allow_new_cookies: bool,
    timeout: Option<Duration>,
}

impl ClientState {
    fn new(use_auth: bool, options: &HttpOptions) -> Self {
        Self {
            use_auth,
            default_headers: BTreeMap::new(),
            cookies: if use_auth {
                CookieJars::authenticated(options)
            } else {
                CookieJars::default()
            },
            apply_cookies: true,
            update_cookies: true,
            allow_new_cookies: true,
            timeout: None,
        }
    }
}

impl HttpWorker {
    fn new(options: HttpOptions, client: Client) -> Self {
        let unauthenticated = ClientState::new(false, &options);
        let authenticated = ClientState::new(true, &options);
        Self {
            options,
            client,
            clients: BTreeMap::from([(0, unauthenticated), (1, authenticated)]),
            next_client_id: 2,
        }
    }

    fn handle(
        &mut self,
        input: JsonValue,
        runtime: &tokio::runtime::Runtime,
    ) -> Result<WorkerReply, String> {
        let command: BridgeCommand = serde_json::from_value(input)
            .map_err(|error| format!("invalid Http command: {error}"))?;
        match command {
            BridgeCommand::Request {
                client_id,
                method,
                url,
                headers,
                body,
                bytes,
            } => self.request(runtime, client_id, &method, &url, headers, body, bytes),
            BridgeCommand::NewClient { use_auth } => {
                let mut source = ClientState::new(use_auth, &self.options);
                if use_auth {
                    source.cookies = self
                        .clients
                        .get(&1)
                        .ok_or_else(|| "default HTTP client is unavailable".to_owned())?
                        .cookies
                        .clone();
                }
                let client_id = self.next_client_id;
                self.next_client_id = self
                    .next_client_id
                    .checked_add(1)
                    .ok_or_else(|| "HTTP client IDs are exhausted".to_owned())?;
                self.clients.insert(client_id, source);
                Ok(WorkerReply::Client(client_id))
            }
            BridgeCommand::SetDefaultHeaders { client_id, headers } => {
                let state = self.client_mut(client_id)?;
                for (name, value) in headers {
                    set_header(&mut state.default_headers, name, value);
                }
                Ok(WorkerReply::Json(JsonValue::Null, None))
            }
            BridgeCommand::SetCookiePolicy {
                client_id,
                setting,
                enabled,
            } => {
                let state = self.client_mut(client_id)?;
                match setting.as_str() {
                    "apply" => state.apply_cookies = enabled,
                    "update" => state.update_cookies = enabled,
                    "allowNew" => state.allow_new_cookies = enabled,
                    _ => return Err(format!("unknown cookie policy setting: {setting}")),
                }
                Ok(WorkerReply::Json(JsonValue::Null, None))
            }
            BridgeCommand::SetTimeout {
                client_id,
                timeout_ms,
            } => {
                let state = self.client_mut(client_id)?;
                state.timeout = Some(Duration::from_millis(timeout_ms));
                Ok(WorkerReply::Json(JsonValue::Null, None))
            }
            BridgeCommand::ResetAuthCookies { client_id } => {
                let use_auth = self.client_mut(client_id)?.use_auth;
                self.client_mut(client_id)?.cookies = if use_auth {
                    CookieJars::authenticated(&self.options)
                } else {
                    CookieJars::default()
                };
                Ok(WorkerReply::Json(JsonValue::Null, None))
            }
            BridgeCommand::ClearOtherCookies { client_id } => {
                let state = self.client_mut(client_id)?;
                if !state.use_auth {
                    state.cookies.clear();
                }
                Ok(WorkerReply::Json(JsonValue::Null, None))
            }
        }
    }

    fn client_mut(&mut self, client_id: u64) -> Result<&mut ClientState, String> {
        self.clients
            .get_mut(&client_id)
            .ok_or_else(|| format!("HTTP client {client_id} does not exist"))
    }

    fn request(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        client_id: u64,
        method: &str,
        url: &str,
        request_headers: BTreeMap<String, String>,
        body: Option<RequestBody>,
        bytes: bool,
    ) -> Result<WorkerReply, String> {
        let mut state = self
            .clients
            .get(&client_id)
            .cloned()
            .ok_or_else(|| format!("HTTP client {client_id} does not exist"))?;
        let mut current_url = parse_allowed_url(url, &self.options.allow_urls)?;
        let mut current_method = Method::from_bytes(method.as_bytes())
            .map_err(|_| format!("invalid HTTP method: {method}"))?;
        let mut current_body = body.map(RequestBody::into_bytes);
        let mut carry_headers = state.default_headers.clone();
        for (name, value) in request_headers {
            set_header(&mut carry_headers, name, value);
        }

        for redirect in 0..=self.options.max_redirects {
            let mut headers = carry_headers.clone();
            self.apply_host_credentials(&state, &current_url, &mut headers);
            let timeout = state
                .timeout
                .filter(|timeout| !timeout.is_zero())
                .map(|timeout| timeout.min(self.options.request_timeout))
                .unwrap_or(self.options.request_timeout);
            let mut builder = self
                .client
                .request(current_method.clone(), current_url.as_str())
                .timeout(timeout);
            // A server may ignore identity. Keep its encoding visible so
            // download validation can reject offsets for compressed bytes.
            if header_value(&headers, "accept-encoding")
                .is_some_and(|v| v.eq_ignore_ascii_case("identity"))
            {
                builder = builder.gzip(false).brotli(false).deflate(false).zstd(false);
            }
            for (name, value) in &headers {
                builder = builder.header(name.as_str(), value.as_str());
            }
            if let Some(body) = &current_body {
                builder = builder.body(body.clone());
            }
            if headers.keys().any(|name| name.eq_ignore_ascii_case("host")) {
                return Err("HTTP Host header overrides are not supported".to_owned());
            }
            let response = runtime
                .block_on(builder.send())
                .map_err(|error| format!("HTTP {method} {current_url} failed: {error}"))?;
            let status = response.status();
            let response_url = response.uri().to_string();
            let response_headers = collect_headers(response.headers());
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned);
            self.update_cookies(&mut state, &current_url, &response_headers);
            self.clients.insert(client_id, state.clone());
            let mut stream = response.bytes_stream();
            let body_bytes = runtime.block_on(async {
                let mut body = Vec::new();
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk
                        .map_err(|error| format!("could not read HTTP response body: {error}"))?;
                    if chunk.len() > self.options.max_response_bytes.saturating_sub(body.len()) {
                        return Err("HTTP response exceeded the host byte limit".to_owned());
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok::<_, String>(body)
            })?;
            if is_redirect(status.as_u16()) {
                let location = location.ok_or_else(|| {
                    format!("HTTP redirect from {current_url} did not include a Location header")
                })?;
                if redirect == self.options.max_redirects {
                    return Err(format!(
                        "HTTP request exceeded {} redirects",
                        self.options.max_redirects
                    ));
                }
                let next_url =
                    redirect_destination(&current_url, &location, &self.options.allow_urls)?;
                if !same_origin(&current_url, &next_url) {
                    remove_sensitive_headers(&mut carry_headers);
                }
                if (status.as_u16() == 303 && current_method != Method::HEAD)
                    || ((status.as_u16() == 301 || status.as_u16() == 302)
                        && current_method != Method::GET
                        && current_method != Method::HEAD)
                {
                    current_method = Method::GET;
                    current_body = None;
                    remove_header(&mut carry_headers, "content-length");
                    remove_header(&mut carry_headers, "content-type");
                }
                current_url = next_url;
                continue;
            }

            let has_host_auth = state.use_auth
                && (!self.options.authentication.headers.is_empty()
                    || !self.options.authentication.cookies.is_empty());
            let visible_headers = if has_host_auth || !self.options.allow_all_response_headers {
                response_headers
                    .iter()
                    .filter(|(name, _)| {
                        matches!(
                            name.as_str(),
                            "content-type"
                                | "date"
                                | "content-length"
                                | "last-modified"
                                | "etag"
                                | "cache-control"
                                | "content-encoding"
                                | "content-disposition"
                                | "connection"
                        )
                    })
                    .map(|(name, values)| (name.clone(), values.clone()))
                    .collect()
            } else {
                response_headers.clone()
            };
            self.clients.insert(client_id, state);
            return Ok(WorkerReply::Json(
                json!({
                    "url": response_url,
                    "code": status.as_u16(),
                    "body": if bytes {
                        JsonValue::Null
                    } else {
                        JsonValue::String(decode_text(&body_bytes, &response_headers))
                    },
                    "headers": visible_headers,
                    "isOk": status.is_success(),
                }),
                bytes.then_some(body_bytes),
            ));
        }
        Err("HTTP redirect loop ended unexpectedly".to_owned())
    }

    fn apply_host_credentials(
        &self,
        state: &ClientState,
        url: &Url,
        headers: &mut BTreeMap<String, String>,
    ) {
        let host = url.host_str().unwrap_or_default();
        if state.use_auth && url.scheme() == "https" {
            for (domain, values) in &self.options.authentication.headers {
                if domain_matches(host, domain) {
                    for (name, value) in values {
                        set_header(headers, name.clone(), value.clone());
                    }
                }
            }
        }
        if state.apply_cookies {
            let generated = state.cookies.header(url);
            if !generated.is_empty() {
                let existing = header_value(headers, "cookie");
                set_header(
                    headers,
                    "Cookie".to_owned(),
                    existing
                        .filter(|value| !value.is_empty())
                        .map(|value| format!("{value}; {generated}"))
                        .unwrap_or(generated),
                );
            }
        }
    }

    fn update_cookies(
        &self,
        state: &mut ClientState,
        url: &Url,
        headers: &BTreeMap<String, Vec<String>>,
    ) {
        if state.update_cookies {
            for value in headers.get("set-cookie").into_iter().flatten() {
                state.cookies.add(value, url, state.allow_new_cookies);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum BridgeCommand {
    Request {
        #[serde(rename = "clientId")]
        client_id: u64,
        method: String,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        body: Option<RequestBody>,
        #[serde(default)]
        bytes: bool,
    },
    NewClient {
        #[serde(rename = "useAuth")]
        use_auth: bool,
    },
    SetDefaultHeaders {
        #[serde(rename = "clientId")]
        client_id: u64,
        headers: BTreeMap<String, String>,
    },
    SetCookiePolicy {
        #[serde(rename = "clientId")]
        client_id: u64,
        setting: String,
        enabled: bool,
    },
    SetTimeout {
        #[serde(rename = "clientId")]
        client_id: u64,
        #[serde(rename = "timeoutMs")]
        timeout_ms: u64,
    },
    ResetAuthCookies {
        #[serde(rename = "clientId")]
        client_id: u64,
    },
    ClearOtherCookies {
        #[serde(rename = "clientId")]
        client_id: u64,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RequestBody {
    Text(String),
    Bytes(Vec<u8>),
}

impl RequestBody {
    fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Text(value) => value.into_bytes(),
            Self::Bytes(value) => value,
        }
    }
}

fn parse_allowed_url(url: &str, allowed: &[String]) -> Result<Url, String> {
    let url = Url::parse(url).map_err(|error| format!("invalid HTTP URL {url:?}: {error}"))?;
    ensure_allowed(&url, allowed)?;
    Ok(url)
}

fn ensure_allowed(url: &Url, allowed: &[String]) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "HTTP URL uses unsupported scheme: {}",
            url.scheme()
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| format!("HTTP URL has no host: {url}"))?;
    if allowed.iter().any(|domain| domain_matches(host, domain)) {
        Ok(())
    } else {
        Err(format!("HTTP URL is not permitted by allowUrls: {url}"))
    }
}

fn domain_matches(host: &str, configured_domain: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let configured = configured_domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if let Some(suffix) = configured.strip_prefix('.') {
        host == suffix || host.ends_with(&format!(".{suffix}"))
    } else {
        host == configured
    }
}

fn redirect_destination(current: &Url, location: &str, allowed: &[String]) -> Result<Url, String> {
    let next = current
        .join(location)
        .map_err(|error| format!("invalid redirect destination: {error}"))?;
    ensure_allowed(&next, allowed)?;
    if current.scheme() == "https" && next.scheme() == "http" {
        return Err("HTTPS redirects may not downgrade to HTTP".to_owned());
    }
    Ok(next)
}

fn same_origin(left: &Url, right: &Url) -> bool {
    left.scheme() == right.scheme()
        && left.host_str().map(str::to_ascii_lowercase)
            == right.host_str().map(str::to_ascii_lowercase)
        && left.port_or_known_default() == right.port_or_known_default()
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn collect_headers(headers: &wreq::header::HeaderMap) -> BTreeMap<String, Vec<String>> {
    let mut result = BTreeMap::<String, Vec<String>>::new();
    for (name, value) in headers {
        result
            .entry(name.as_str().to_ascii_lowercase())
            .or_default()
            .push(value.to_str().unwrap_or_default().to_owned());
    }
    result
}

fn decode_text(bytes: &[u8], headers: &BTreeMap<String, Vec<String>>) -> String {
    let charset = headers
        .get("content-type")
        .and_then(|values| values.first())
        .and_then(|value| value.parse::<mime::Mime>().ok())
        .and_then(|mime| {
            mime.get_param("charset")
                .map(|charset| charset.as_str().to_owned())
        });
    let encoding = charset
        .as_deref()
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(bytes).0.into_owned()
}

fn set_header(headers: &mut BTreeMap<String, String>, name: String, value: String) {
    remove_header(headers, &name);
    headers.insert(name, value);
}

fn remove_header(headers: &mut BTreeMap<String, String>, name: &str) {
    headers.retain(|key, _| !key.eq_ignore_ascii_case(name));
}

fn header_value(headers: &BTreeMap<String, String>, name: &str) -> Option<String> {
    headers
        .iter()
        .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then(|| value.clone()))
}

fn remove_sensitive_headers(headers: &mut BTreeMap<String, String>) {
    for name in ["authorization", "cookie", "proxy-authorization"] {
        remove_header(headers, name);
    }
}

const HTTP_SHIM: &str = r#"
(() => {
    const nativeCall = globalThis.__magpieHttpCall;
    delete globalThis.__magpieHttpCall;
    const invoke = command => nativeCall(JSON.stringify(command));
    const request = (clientId, method, url, headers, body, bytes) =>
        invoke({ kind: "request", clientId, method, url, headers: headers || {}, body, bytes });
    const bytesBody = body => {
        if (typeof body === "string") return body;
        if (body instanceof ArrayBuffer) return Array.from(new Uint8Array(body));
        if (ArrayBuffer.isView(body)) return Array.from(new Uint8Array(body.buffer, body.byteOffset, body.byteLength));
        if (Array.isArray(body)) return body;
        throw new TypeError("HTTP request body must be a string, Uint8Array, or byte array");
    };
    const customClient = getId => ({
        clientId: String(getId()),
        request(method, url, headers = {}, useBytes = false) {
            return request(getId(), method, url, headers, null, useBytes);
        },
        requestWithBody(method, url, body, headers = {}, useBytes = false) {
            return request(getId(), method, url, headers, bytesBody(body), useBytes);
        },
        GET(url, headers = {}, useBytes = false) {
            return request(getId(), "GET", url, headers, null, useBytes);
        },
        POST(url, body, headers = {}, useBytes = false) {
            return request(getId(), "POST", url, headers, bytesBody(body), useBytes);
        },
        setDefaultHeaders(headers) {
            invoke({ kind: "setDefaultHeaders", clientId: getId(), headers: headers || {} });
        },
        setDoApplyCookies(enabled) {
            invoke({ kind: "setCookiePolicy", clientId: getId(), setting: "apply", enabled: !!enabled });
        },
        setDoUpdateCookies(enabled) {
            invoke({ kind: "setCookiePolicy", clientId: getId(), setting: "update", enabled: !!enabled });
        },
        setDoAllowNewCookies(enabled) {
            invoke({ kind: "setCookiePolicy", clientId: getId(), setting: "allowNew", enabled: !!enabled });
        },
        setTimeout(timeoutMs) {
            if (!Number.isSafeInteger(timeoutMs) || timeoutMs < 0) {
                throw new TypeError("HTTP timeout must be a non-negative integer");
            }
            invoke({ kind: "setTimeout", clientId: getId(), timeoutMs });
        },
        resetAuthCookies() {
            invoke({ kind: "resetAuthCookies", clientId: getId() });
        },
        clearOtherCookies() {
            invoke({ kind: "clearOtherCookies", clientId: getId() });
        },
    });
    const unauthenticated = customClient(() => 0);
    const authenticated = customClient(() => 1);
    globalThis.http = {
        request(method, url, headers = {}, useAuth = false, useBytes = false) {
            return (useAuth ? authenticated : unauthenticated).request(method, url, headers, useBytes);
        },
        requestWithBody(method, url, body, headers = {}, useAuth = false, useBytes = false) {
            return (useAuth ? authenticated : unauthenticated).requestWithBody(method, url, body, headers, useBytes);
        },
        GET(url, headers = {}, useAuth = false, useBytes = false) {
            return (useAuth ? authenticated : unauthenticated).GET(url, headers, useBytes);
        },
        POST(url, body, headers = {}, useAuth = false, useBytes = false) {
            return (useAuth ? authenticated : unauthenticated).POST(url, body, headers, useBytes);
        },
        newClient(useAuth = false) {
            return customClient(invoke({ kind: "newClient", useAuth: !!useAuth }));
        },
        getDefaultClient(useAuth = false) {
            return useAuth ? authenticated : unauthenticated;
        },
    };
})();
"#;

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        thread,
        time::Duration,
    };

    use serde_json::json;

    use super::{HttpAuthentication, HttpOptions, HttpPackage};
    use crate::runtime::PluginRuntime;
    #[test]
    fn media_modifier_survives_gc_and_rewrites_each_resource() {
        let (base, server) = fixture_server(5);
        let mut runtime = PluginRuntime::load(
            "media",
            r#"
            source.enable = source.disable = () => {};
            class Stream extends HLSSource {
                getRequestModifier() {
                    return new class extends RequestModifier {
                        count = 0;
                        modifyRequest(url, headers) {
                            headers["X-Sequence"] = String(++this.count);
                            if (headers.Range) {
                                headers["X-Range"] = headers.Range;
                                delete headers.Range;
                            }
                            return {url: url.replace("/original/", "/"), headers};
                        }
                    };
                }
            }
            source.stream = () => new Stream({url:"fixture"});
        "#,
            &json!({}),
        )
        .unwrap();
        runtime.enable().unwrap();
        let package = HttpPackage::new("media", HttpOptions::new(["127.0.0.1"])).unwrap();
        let media = package
            .media_session(&runtime, &runtime.call_source("stream", &[]).unwrap())
            .unwrap();
        let paths = [
            "playlist.m3u8",
            "segment.ts",
            "captions.vtt",
            "binary",
            "download",
        ];
        for path in paths {
            runtime.collect_garbage();
            let response = media
                .get(
                    &format!("{base}/original/{path}"),
                    (path == "download").then_some("bytes=4-7"),
                )
                .unwrap();
            assert_eq!(response.url, format!("{base}/{path}"));
            assert_eq!(response.status, 200);
            if path == "binary" {
                assert_eq!(response.body, [0, 127, 255]);
            }
        }
        drop(media);
        runtime.disable().unwrap();
        runtime.unload().unwrap();
        let seen = server.join().unwrap();
        for (i, request) in seen.iter().enumerate() {
            assert_eq!(request.target, format!("/{}", paths[i]));
            assert!(request.headers.contains(&format!("x-sequence: {}", i + 1)));
        }
        assert!(seen[4].headers.contains("x-range: bytes=4-7"));
        assert!(!seen[4].headers.contains("\r\nrange:"));
    }

    #[test]
    fn unmodified_media_preserves_partial_content_and_enforces_redirects() {
        let (base, server) = fixture_server(2);
        let mut runtime = PluginRuntime::load(
            "media",
            "source.enable = () => {}; source.stream = () => new VideoUrlSource({});",
            &json!({}),
        )
        .unwrap();
        runtime.enable().unwrap();
        let package = HttpPackage::new("media", HttpOptions::new(["127.0.0.1"])).unwrap();
        let media = package
            .media_session(&runtime, &runtime.call_source("stream", &[]).unwrap())
            .unwrap();
        let response = media
            .get(&format!("{base}/partial"), Some("bytes=4-6"))
            .unwrap();
        assert_eq!(response.status, 206);
        assert_eq!(response.headers["content-range"], ["bytes 4-6/10"]);
        assert!(!response.headers.contains_key("set-cookie"));
        assert_eq!(response.body, b"456");
        let denied = media
            .get(&format!("{base}/redirect-denied"), None)
            .unwrap_err();
        assert!(denied.to_string().contains("allowUrls"));
        let seen = server.join().unwrap();
        assert!(seen[0].headers.contains("range: bytes=4-6"));
    }

    #[test]
    fn media_rejects_cross_plugin_values_and_unsafe_rewrites() {
        use super::media::MediaError;
        let mut runtime = PluginRuntime::load(
            "media",
            r#"
            source.enable = () => {};
            source.stream = () => new VideoUrlSource({requestModifier: {
                modifyRequest(url, headers) {
                    if (url.endsWith("foreign")) return {url:"https://other.invalid/", headers};
                    if (url.endsWith("downgrade")) return {url:"http://example.invalid/", headers};
                    if (url.endsWith("host")) return {url, headers:{HOST:"other.invalid"}};
                    if (url.endsWith("invalid")) return {headers};
                    throw new Error("modifier failed");
                }
            }});
        "#,
            &json!({}),
        )
        .unwrap();
        runtime.enable().unwrap();
        let source = runtime.call_source("stream", &[]).unwrap();
        let package = HttpPackage::new("media", HttpOptions::new(["example.invalid"])).unwrap();
        let other = HttpPackage::new("other", HttpOptions::new(["example.invalid"])).unwrap();
        assert!(matches!(
            other.media_session(&runtime, &source),
            Err(MediaError::WrongOwner)
        ));
        let mut another =
            PluginRuntime::load("media", "source.enable = () => {};", &json!({})).unwrap();
        another.enable().unwrap();
        assert!(matches!(
            package.media_session(&another, &source),
            Err(MediaError::Plugin(
                crate::runtime::PluginError::WrongRuntime { .. }
            ))
        ));
        let media = package.media_session(&runtime, &source).unwrap();
        for url in [
            "https://other.invalid/",
            "https://example.invalid/foreign",
            "https://example.invalid/downgrade",
            "https://user@example.invalid/",
        ] {
            assert!(matches!(media.get(url, None), Err(MediaError::Denied)));
        }
        for path in ["host", "invalid"] {
            assert!(matches!(
                media.get(&format!("https://example.invalid/{path}"), None),
                Err(MediaError::InvalidModifier)
            ));
        }
        assert!(matches!(
            media.get("https://example.invalid/throw", None),
            Err(MediaError::Plugin(_))
        ));
    }

    #[test]
    fn secure_cookies_resist_related_domain_overlays_and_survive_snapshots() {
        for (secure, other) in [
            ("example.com", "api.example.com"),
            ("api.example.com", "example.com"),
        ] {
            let mut jar = super::CookieJars::default();
            let origin = format!("https://{secure}/").parse().unwrap();
            let sibling = format!("http://{other}/").parse().unwrap();
            jar.add(
                &format!("session=protected; Domain={secure}; Secure; Path=/"),
                &origin,
                true,
            );
            let mut snapshot = jar.clone();
            snapshot.add(
                &format!("session=plain; Domain={other}; Path=/"),
                &sibling,
                true,
            );
            assert_eq!(
                snapshot.header(&"https://api.example.com/".parse().unwrap()),
                "session=protected"
            );
            snapshot.add(
                &format!("session=other; Domain={other}; Path=/"),
                &format!("https://{other}/").parse().unwrap(),
                false,
            );
            assert_eq!(snapshot.0.get_all().count(), 1);
            snapshot.clear();
            assert_eq!(jar.header(&origin), "session=protected");
        }
    }

    fn download_runtime() -> PluginRuntime {
        let mut runtime = PluginRuntime::load(
            "download",
            r#"
            source.enable = source.disable = () => {};
            source.file = () => new VideoUrlSource({requestModifier: {
                sequence: 0,
                modifyRequest(url, headers) {
                    headers["X-Request"] = String(++this.sequence);
                    headers["accept-encoding"] = "gzip";
                    return {url: url + "/" + this.sequence, headers};
                }
            }});
        "#,
            &json!({}),
        )
        .unwrap();
        runtime.enable().unwrap();
        runtime
    }

    fn download_package() -> HttpPackage {
        let mut options = HttpOptions::new(["127.0.0.1"]);
        options.max_response_bytes = 3;
        HttpPackage::new("download", options).unwrap()
    }

    #[test]
    fn downloads_modified_ranges_to_a_writer_under_the_per_response_limit() {
        let (base, server) = fixture_server(3);
        let runtime = download_runtime();
        let media = download_package()
            .media_session(&runtime, &runtime.call_source("file", &[]).unwrap())
            .unwrap();
        let mut output = Vec::new();
        let count = media
            .download_to(&format!("{base}/chunks"), 10, &mut output)
            .unwrap();
        assert_eq!(count, 8);
        assert_eq!(output, b"abcdef\x00\xff");
        let seen = server.join().unwrap();
        for (i, range) in ["0-2", "3-5", "6-7"].iter().enumerate() {
            assert_eq!(seen[i].target, format!("/chunks/{}", i + 1));
            assert!(seen[i].headers.contains(&format!("x-request: {}", i + 1)));
            assert!(
                seen[i]
                    .headers
                    .contains(&format!("range: bytes={range}\r\n"))
            );
            assert!(seen[i].headers.contains("accept-encoding: identity"));
            assert!(!seen[i].headers.contains("gzip"));
        }
    }

    #[test]
    fn downloads_stop_before_appending_changed_or_oversized_content() {
        use super::media::DownloadError;
        let (base, server) = fixture_server(3);
        let runtime = download_runtime();
        let mut output = Vec::new();
        let file = runtime.call_source("file", &[]).unwrap();
        let media = download_package().media_session(&runtime, &file).unwrap();
        assert!(matches!(
            media.download_to(&format!("{base}/chunks"), 7, &mut output),
            Err(DownloadError::Limit)
        ));
        assert!(output.is_empty());
        let file = runtime.call_source("file", &[]).unwrap();
        let media = download_package().media_session(&runtime, &file).unwrap();
        assert!(matches!(
            media.download_to(&format!("{base}/changed"), 8, &mut output),
            Err(DownloadError::Validator)
        ));
        assert_eq!(output, b"abc");
        server.join().unwrap();
    }

    #[derive(Debug)]
    struct SeenRequest {
        target: String,
        headers: String,
        body: Vec<u8>,
    }

    fn fixture_server(requests: usize) -> (String, thread::JoinHandle<Vec<SeenRequest>>) {
        let listener = TcpListener::bind("0.0.0.0:0").expect("bind HTTP fixture");
        let port = listener.local_addr().expect("fixture address").port();
        listener.set_nonblocking(true).unwrap();
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..requests {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(value) => break value,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("fixture accept failed or timed out: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let request = read_request(&mut stream);
                let header_end = request
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .expect("fixture request headers");
                let request_headers = String::from_utf8_lossy(&request[..header_end]).into_owned();
                let target = request_headers
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or_default()
                    .to_owned();
                let headers = request_headers.to_ascii_lowercase();
                let response = match target.as_str() {
                    "/text" => b"HTTP/1.1 200 OK\r\nX-Result: text\r\nX-Result: second\r\nSet-Cookie: session=updated; Domain=127.0.0.1\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(),
                    "/latin1" => b"HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=windows-1252\r\nContent-Length: 4\r\nConnection: close\r\n\r\ncaf\xe9".to_vec(),
                    "/missing" => b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno".to_vec(),
                    "/partial" => b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-6/10\r\nContent-Length: 3\r\nSet-Cookie: private=value\r\nConnection: close\r\n\r\n456".to_vec(),
                    "/chunks/1" | "/changed/1" => b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-2/8\r\nETag: \"one\"\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc".to_vec(),
                    "/chunks/2" => b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/8\r\nETag: \"one\"\r\nContent-Length: 3\r\nConnection: close\r\n\r\ndef".to_vec(),
                    "/changed/2" => b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/8\r\nETag: \"two\"\r\nContent-Length: 3\r\nConnection: close\r\n\r\nXYZ".to_vec(),
                    "/chunks/3" => b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 6-7/8\r\nETag: \"one\"\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\x00\xff".to_vec(),
                    "/large" => {
                        let mut bytes=b"HTTP/1.1 200 OK\r\nContent-Length: 4194304\r\nConnection: close\r\n\r\n".to_vec();
                        bytes.extend((0..4194304).map(|i|i as u8));
                        bytes
                    }
                    "/binary" => b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\n\x00\x7f\xff".to_vec(),
                    "/redirect-denied" => b"HTTP/1.1 302 Found\r\nLocation: http://example.invalid/never\r\nSet-Cookie: challenge=retained; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    "/redirect-auth" => b"HTTP/1.1 302 Found\r\nLocation: /auth-check\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    "/redirect-cross-origin" => format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.2:{port}/cross-origin-check\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes(),
                    _ => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec(),
                };
                let _ = stream.write_all(&response);
                seen.push(SeenRequest {
                    target,
                    headers,
                    body: request[header_end + 4..].to_vec(),
                });
            }
            seen
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    fn read_request(stream: &mut TcpStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let count = stream.read(&mut buffer).expect("read fixture request");
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..header_end]);
                let content_length = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if bytes.len() >= header_end + 4 + content_length {
                    break;
                }
            }
        }
        bytes
    }

    fn package() -> HttpPackage {
        let mut options = HttpOptions::new(["127.0.0.1", "127.0.0.2"]);
        options.authentication = HttpAuthentication {
            headers: [(
                "127.0.0.1".to_owned(),
                [("Authorization".to_owned(), "Bearer host-token".to_owned())].into(),
            )]
            .into(),
            cookies: [(
                "127.0.0.1".to_owned(),
                [("auth".to_owned(), "host-cookie".to_owned())].into(),
            )]
            .into(),
        };
        HttpPackage::new("http-fixture", options).expect("start HTTP package")
    }

    const SCRIPT: &str = r#"
        source.enable = function () {};
        source.disable = function () {};
        source.exercise = function (base) {
            const text = http.GET(base + "/text", { "X-Plugin": "fixture" }, true);
            const binary = http.GET(base + "/binary", {}, false, true);
            const license = http.POST(base + "/license", new Uint8Array([9, 1, 2, 3, 9]).subarray(1, 4), {}, false, true);
            const redirected = http.GET(base + "/redirect-auth", {}, true);
            const privateClient = http.newClient(true);
            privateClient.setDefaultHeaders({ "X-Client": "separate" });
            const clientResult = privateClient.GET(base + "/auth-check");
            return {
                text,
                binary: Array.from(binary.body),
                license: Array.from(license.body),
                redirected,
                clientResult,
            };
        };
        source.crossOrigin = function (base) {
            return http.GET(base + "/redirect-cross-origin", {Authorization: "Bearer caller", Cookie: "caller=secret", "Proxy-Authorization": "Basic caller"}, false);
        };
        source.one = function (base) {
            return http.GET(base + "/text", {}, true).code;
        };
        source.deniedRedirect = function (base) {
            try { http.GET(base + "/redirect-denied"); } catch (error) { return error.message; }
        };
        source.disallowed = function () {
            try {
                http.GET("http://example.invalid/never");
            } catch (error) {
                return error.message;
            }
        };
    "#;

    fn load(package: &HttpPackage) -> PluginRuntime {
        PluginRuntime::load_with_packages("http-fixture", SCRIPT, &json!({}), &[package])
            .expect("load plugin with HTTP")
    }

    #[test]
    fn collected_clients_release_state_but_detached_methods_keep_it_alive() {
        let bridge =
            std::sync::Arc::new(super::HttpBridge::start(HttpOptions::new(["localhost"])).unwrap());
        let rt = rquickjs::Runtime::new().unwrap();
        let ctx = rquickjs::Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            super::install_bridge(&ctx, bridge.clone()).unwrap();
            ctx.eval::<(), _>(
                r#"
                globalThis.keep = http.newClient(true).setTimeout;
                for (let i=0;i<32;i++) {
                    const client=http.newClient(i%2 === 0);
                    client.cycle=client;
                }
            "#,
            )
            .unwrap();
        });
        rt.run_gc();
        let present = |id: u64| {
            bridge
                .call(&json!({"kind":"clearOtherCookies","clientId":id}).to_string())
                .is_ok()
        };
        assert!((0..=2).all(present));
        assert!((3..35).all(|id| !present(id)));
        ctx.with(|ctx| {
            ctx.eval::<(), _>("keep(100); delete globalThis.keep;")
                .unwrap()
        });
        rt.run_gc();
        assert!(!present(2));
        assert!(present(0) && present(1));
    }

    #[test]
    fn large_binary_response_is_a_native_typed_array() {
        let (base, server) = fixture_server(1);
        let mut runtime=PluginRuntime::load_with_packages("http-fixture",r#"
            source.enable = () => {};
            source.fetch = url => {
                const result=http.GET(url,{},false,true);
                return [result.code,result.body instanceof Uint8Array,result.body.length,result.body[0],result.body[4194303]];
            };
        "#,&json!({}),&[&package()]).unwrap();
        runtime.enable().unwrap();
        let url = runtime
            .value_from_json(&json!(format!("{base}/large")))
            .unwrap();
        let result = runtime.call_source("fetch", &[url]).unwrap();
        assert_eq!(
            runtime.value_to_json(&result).unwrap(),
            json!([200, true, 4194304, 0, 255])
        );
        server.join().unwrap();
    }

    #[test]
    fn quickjs_http_withholds_host_credentials_on_plaintext_requests() {
        let (base, server) = fixture_server(6);
        let package = package();
        let mut runtime = load(&package);
        runtime.enable().expect("enable HTTP fixture");
        let base = runtime
            .value_from_json(&json!(base))
            .expect("base argument");
        let result = runtime
            .call_source("exercise", &[base])
            .expect("run HTTP fixture through QuickJS");
        let result = runtime.value_to_json(&result).expect("read result");
        assert_eq!(result["text"]["body"], "hello");
        assert_eq!(result["text"]["code"], 200);
        assert_eq!(result["text"]["headers"]["content-length"][0], "5");
        assert!(result["text"]["headers"].get("set-cookie").is_none());
        assert!(result["text"]["headers"].get("x-result").is_none());
        assert_eq!(result["binary"], json!([0, 127, 255]));
        assert_eq!(result["license"], json!([111, 107]));
        assert_eq!(
            result["redirected"]["url"]
                .as_str()
                .unwrap()
                .ends_with("/auth-check"),
            true
        );

        let seen = server.join().expect("fixture server joined");
        for request in &seen {
            assert!(!request.headers.contains("authorization:"));
            assert!(!request.headers.contains("auth=host-cookie"));
        }
        assert!(seen[0].headers.contains("x-plugin: fixture"));
        assert_eq!(seen[2].body, vec![1, 2, 3]);
        assert!(seen[5].headers.contains("x-client: separate"));
        assert!(seen[5].headers.contains("cookie: session=updated"));
    }

    #[test]
    fn validates_allow_urls_before_the_initial_request() {
        let package = package();
        let mut runtime = load(&package);
        runtime.enable().expect("enable HTTP fixture");
        let result = runtime
            .call_source("disallowed", &[])
            .expect("catch denial");
        let result = runtime.value_to_json(&result).expect("read denial");
        assert!(
            result
                .as_str()
                .unwrap()
                .contains("not permitted by allowUrls")
        );
    }

    #[test]
    fn validates_redirect_destinations_and_does_not_leak_credentials() {
        let (base, server) = fixture_server(2);
        let package = package();
        let mut runtime = load(&package);
        runtime.enable().expect("enable HTTP fixture");
        let base = runtime
            .value_from_json(&json!(base))
            .expect("base argument");
        let result = runtime
            .call_source("crossOrigin", &[base])
            .expect("follow permitted redirect");
        let result = runtime
            .value_to_json(&result)
            .expect("read redirect response");
        assert_eq!(result["code"], 200);
        let seen = server.join().expect("fixture server joined");
        assert_eq!(seen[0].target, "/redirect-cross-origin");
        assert_eq!(seen[1].target, "/cross-origin-check");
        assert!(!seen[1].headers.contains("authorization:"));
        assert!(!seen[1].headers.contains("cookie:"));
        assert!(!seen[1].headers.contains("proxy-authorization:"));
    }

    fn cookie_headers(worker: &super::HttpWorker, state: &super::ClientState, url: &str) -> String {
        let mut headers = std::collections::BTreeMap::new();
        worker.apply_host_credentials(state, &url::Url::parse(url).unwrap(), &mut headers);
        super::header_value(&headers, "cookie").unwrap_or_default()
    }

    #[test]
    fn matching_https_requests_receive_captured_headers_and_secure_cookies() {
        let mut options = HttpOptions::new(["example.test", ".example.test"]);
        options.authentication.headers.insert(
            ".example.test".into(),
            [("Authorization".into(), "Bearer fixture".into())].into(),
        );
        options.authentication.cookies = [
            (
                "example.test".into(),
                [("host".into(), "fixture".into())].into(),
            ),
            (
                ".example.test".into(),
                [("domain".into(), "fixture".into())].into(),
            ),
        ]
        .into();
        let worker = super::HttpWorker::new(options.clone(), wreq::Client::new());
        let state = super::ClientState::new(true, &options).clone();
        let mut headers = std::collections::BTreeMap::new();
        let url = url::Url::parse("https://sub.example.test/").unwrap();
        worker.apply_host_credentials(&state, &url, &mut headers);
        assert_eq!(
            super::header_value(&headers, "authorization").as_deref(),
            Some("Bearer fixture")
        );
        assert_eq!(
            super::header_value(&headers, "cookie").as_deref(),
            Some("domain=fixture")
        );
        assert!(cookie_headers(&worker, &state, "https://example.test/").contains("host=fixture"));
        assert!(cookie_headers(&worker, &state, "http://example.test/").is_empty());
        assert!(cookie_headers(&worker, &state, "http://sub.example.test/").is_empty());
    }

    #[test]
    fn cookies_obey_host_domain_path_secure_and_expiry_scope() {
        let options = HttpOptions::new(["example.test", ".example.test", "other.test"]);
        let client = wreq::Client::builder().no_proxy().build().unwrap();
        let worker = super::HttpWorker::new(options.clone(), client);
        let mut state = super::ClientState::new(false, &options);
        worker.update_cookies(
            &mut state,
            &url::Url::parse("https://example.test/private/login").unwrap(),
            &[(
                "set-cookie".to_owned(),
                vec![
                    "session=secret; Secure; Path=/private".to_owned(),
                    "hostOnly=1; Path=/".to_owned(),
                    "foreign=poison; Domain=other.test; Path=/".to_owned(),
                    "deleted=old; Max-Age=0; Path=/".to_owned(),
                ],
            )]
            .into(),
        );
        let secure = cookie_headers(&worker, &state, "https://example.test/private/page");
        assert!(secure.contains("session=secret"));
        assert!(secure.contains("hostOnly=1"));
        assert!(!secure.contains("deleted="));
        assert!(
            !cookie_headers(&worker, &state, "http://example.test/private/page")
                .contains("session=")
        );
        assert!(
            !cookie_headers(&worker, &state, "https://example.test/outside").contains("session=")
        );
        assert!(
            !cookie_headers(&worker, &state, "https://sub.example.test/").contains("hostOnly=")
        );
        assert!(!cookie_headers(&worker, &state, "https://other.test/").contains("foreign="));
    }

    #[test]
    fn rejects_another_plugins_http_package_before_running_its_script() {
        assert!(HttpPackage::new(" ", HttpOptions::new(["example.invalid"])).is_err());
        let package = package();
        let result = PluginRuntime::load_with_packages(
            "other",
            "throw new Error('script ran')",
            &json!({"id": "http-fixture"}),
            &[&package],
        );
        let error = match result {
            Ok(_) => panic!("cross-plugin package accepted"),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains("HTTP package belongs to another plugin")
        );
    }

    #[test]
    fn reusing_a_package_for_one_plugin_does_not_share_cookies_between_runtimes() {
        let (base, server) = fixture_server(2);
        let package = HttpPackage::new("first", HttpOptions::new(["127.0.0.1"])).unwrap();
        for _ in 0..2 {
            let mut plugin =
                PluginRuntime::load_with_packages("first", SCRIPT, &json!({}), &[&package])
                    .unwrap();
            plugin.enable().unwrap();
            let base = plugin.value_from_json(&json!(base)).unwrap();
            drop(plugin.call_source("one", &[base]).unwrap());
        }
        let seen = server.join().unwrap();
        assert!(!seen[0].headers.contains("cookie:"));
        assert!(!seen[1].headers.contains("cookie:"));
    }

    #[test]
    fn grayjay_cookie_clone_and_clear_semantics_match_upstream() {
        let (base, server) = fixture_server(7);
        let package = package();
        let mut plugin = PluginRuntime::load_with_packages(
            "http-fixture",
            r#"
            source.enable = function () {};
            source.disable = function () {};
            source.run = function (base) {
                http.GET(base + "/text", {}, false);
                const publicClient = http.newClient(false);
                publicClient.GET(base + "/public-clone");
                const defaultPublic = http.getDefaultClient(false);
                defaultPublic.GET(base + "/public-default");
                defaultPublic.clearOtherCookies();
                defaultPublic.GET(base + "/public-cleared");
                const auth = http.getDefaultClient(true);
                auth.GET(base + "/text");
                auth.clearOtherCookies();
                auth.GET(base + "/auth-cleared-other");
                auth.resetAuthCookies();
                auth.GET(base + "/auth-reset");
            };
        "#,
            &json!({}),
            &[&package],
        )
        .unwrap();
        plugin.enable().unwrap();
        let base = plugin.value_from_json(&json!(base)).unwrap();
        drop(plugin.call_source("run", &[base]).unwrap());
        let seen = server.join().unwrap();
        assert!(
            !seen[1].headers.contains("cookie:"),
            "new public clients do not copy other cookies"
        );
        assert!(
            seen[2].headers.contains("session=updated"),
            "the default public client keeps its own cookies"
        );
        assert!(
            !seen[3].headers.contains("cookie:"),
            "clearOtherCookies clears public cookies"
        );
        assert!(
            seen[5].headers.contains("session=updated"),
            "authenticated response cookies belong to the current jar"
        );
        assert!(
            !seen[6].headers.contains("session=updated"),
            "resetAuthCookies restores host credentials"
        );
    }

    #[test]
    fn a_denied_redirect_is_rejected_before_contacting_the_destination() {
        let (base, server) = fixture_server(1);
        let package = package();
        let mut runtime = load(&package);
        runtime.enable().unwrap();
        let base = runtime.value_from_json(&json!(base)).unwrap();
        let result = runtime.call_source("deniedRedirect", &[base]).unwrap();
        let message = runtime.value_to_json(&result).unwrap();
        assert!(
            message
                .as_str()
                .unwrap()
                .contains("not permitted by allowUrls")
        );
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 1);
    }

    #[test]
    fn retains_received_cookies_when_a_redirect_is_denied() {
        let (base, server) = fixture_server(2);
        let package = HttpPackage::new("redirect-cookie", HttpOptions::new(["127.0.0.1"])).unwrap();
        let mut plugin = PluginRuntime::load_with_packages(
            "redirect-cookie",
            r#"
            source.enable = function () {};
            source.disable = function () {};
            source.run = function (base) {
                let rejected = false;
                try { http.GET(base + "/redirect-denied"); } catch (error) {
                    rejected = error.message.includes("not permitted by allowUrls");
                }
                http.GET(base + "/retry");
                return rejected;
            };
        "#,
            &json!({}),
            &[&package],
        )
        .unwrap();
        plugin.enable().unwrap();
        let base = plugin.value_from_json(&json!(base)).unwrap();
        let result = plugin.call_source("run", &[base]).unwrap();
        assert_eq!(plugin.value_to_json(&result).unwrap(), json!(true));
        let seen = server.join().unwrap();
        assert!(seen[1].headers.contains("challenge=retained"));
    }

    #[test]
    fn enforces_response_limits_and_decodes_declared_charsets() {
        let (base, server) = fixture_server(3);
        let mut options = HttpOptions::new(["127.0.0.1"]);
        options.max_response_bytes = 4;
        let package = HttpPackage::new("bounded-http", options).unwrap();
        let mut plugin = PluginRuntime::load_with_packages(
            "bounded-http",
            r#"
            source.enable = function () {};
            source.disable = function () {};
            source.run = function (base) {
                let limit;
                try { http.GET(base + "/text"); } catch (error) { limit = error.message; }
                const latin1 = http.GET(base + "/latin1").body;
                const missing = http.GET(base + "/missing");
                return {limit, latin1, missing};
            };
        "#,
            &json!({}),
            &[&package],
        )
        .unwrap();
        plugin.enable().unwrap();
        let base = plugin.value_from_json(&json!(base)).unwrap();
        let result = plugin.call_source("run", &[base]).unwrap();
        let result = plugin.value_to_json(&result).unwrap();
        assert!(
            result["limit"]
                .as_str()
                .unwrap()
                .contains("host byte limit")
        );
        assert_eq!(result["latin1"], "café");
        assert_eq!(result["missing"]["code"], 404);
        assert_eq!(result["missing"]["isOk"], false);
        assert_eq!(server.join().unwrap().len(), 3);
    }

    #[test]
    fn cloned_client_cookies_keep_scope_and_cookie_policy_flags() {
        let options = HttpOptions::new(["example.test"]);
        let worker = super::HttpWorker::new(options.clone(), wreq::Client::new());
        let mut state = super::ClientState::new(false, &options);
        let origin = url::Url::parse("https://example.test/private/login").unwrap();
        worker.update_cookies(
            &mut state,
            &origin,
            &[(
                "set-cookie".into(),
                vec!["kept=old; Secure; Path=/private; Max-Age=300".into()],
            )]
            .into(),
        );
        state.allow_new_cookies = false;
        worker.update_cookies(
            &mut state,
            &origin,
            &[(
                "set-cookie".into(),
                vec![
                    "kept=new; Secure".into(),
                    "kept=broad; Path=/".into(),
                    "kept=domain; Domain=example.test; Path=/private".into(),
                    "ignored=1; Path=/".into(),
                ],
            )]
            .into(),
        );
        assert_eq!(cookie_headers(&worker, &state, "https://example.test/"), "");
        let mut cloned = state.clone();
        assert_eq!(
            cookie_headers(&worker, &cloned, "https://example.test/private/p"),
            "kept=new"
        );
        assert_eq!(
            cookie_headers(&worker, &cloned, "http://example.test/private/p"),
            ""
        );
        assert_eq!(
            cookie_headers(&worker, &cloned, "https://sub.example.test/private/p"),
            ""
        );
        cloned.apply_cookies = false;
        assert_eq!(
            cookie_headers(&worker, &cloned, "https://example.test/private/p"),
            ""
        );
        assert_eq!(
            cookie_headers(&worker, &state, "https://example.test/private/p"),
            "kept=new"
        );
        state.update_cookies = false;
        worker.update_cookies(
            &mut state,
            &origin,
            &[("set-cookie".into(), vec!["kept=bad; Path=/private".into()])].into(),
        );
        assert_eq!(
            cookie_headers(&worker, &state, "https://example.test/private/p"),
            "kept=new"
        );
    }

    #[test]
    fn url_and_redirect_policy_rejects_authority_bypasses_and_downgrades() {
        let allowed = vec![".example.test".to_owned()];
        let source = url::Url::parse("https://example.test/start").unwrap();
        assert!(super::parse_allowed_url("https://sub.example.test/path", &allowed).is_ok());
        assert!(super::parse_allowed_url("https://example.test.evil/path", &allowed).is_err());
        assert!(super::parse_allowed_url("file:///tmp/example.test", &allowed).is_err());
        assert!(super::parse_allowed_url("https://example.test", &[]).is_err());
        assert!(super::redirect_destination(&source, "//other.test/", &allowed).is_err());
        assert!(
            super::redirect_destination(&source, "http://example.test/path", &allowed)
                .unwrap_err()
                .contains("downgrade")
        );
        assert_eq!(
            super::redirect_destination(&source, "/next", &allowed)
                .unwrap()
                .as_str(),
            "https://example.test/next"
        );
    }

    #[test]
    fn host_header_overrides_fail_before_any_connection() {
        let package =
            HttpPackage::new("host-override", HttpOptions::new(["example.invalid"])).unwrap();
        let mut plugin = PluginRuntime::load_with_packages(
            "host-override",
            r#"
            source.enable = function () {};
            source.disable = function () {};
            source.run = function () {
                try { http.GET("https://example.invalid/", {Host: "other.test"}); }
                catch (error) { return error.message; }
            };
        "#,
            &json!({}),
            &[&package],
        )
        .unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("run", &[]).unwrap();
        assert!(
            plugin
                .value_to_json(&result)
                .unwrap()
                .as_str()
                .unwrap()
                .contains("Host header overrides")
        );
    }

    #[test]
    fn response_header_access_is_restricted_for_authenticated_requests() {
        let (base, server) = fixture_server(2);
        let mut options = HttpOptions::new(["127.0.0.1"]);
        options.allow_all_response_headers = true;
        options.authentication.cookies.insert(
            "127.0.0.1".into(),
            [("auth".into(), "private".into())].into(),
        );
        let package = HttpPackage::new("headers", options).unwrap();
        let mut plugin = PluginRuntime::load_with_packages(
            "headers",
            r#"
            source.enable = function () {};
            source.disable = function () {};
            source.run = function (base) {
                const authenticated = http.GET(base + "/text", {}, true);
                const publicResponse = http.GET(base + "/text", {}, false);
                return {
                    authHasCookie: "set-cookie" in authenticated.headers,
                    authHasCustom: "x-result" in authenticated.headers,
                    length: authenticated.headers["content-length"],
                    publicCustom: publicResponse.headers["x-result"]
                };
            };
        "#,
            &json!({}),
            &[&package],
        )
        .unwrap();
        plugin.enable().unwrap();
        let base = plugin.value_from_json(&json!(base)).unwrap();
        let result = plugin.call_source("run", &[base]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "authHasCookie": false, "authHasCustom": false,
                "length": ["5"], "publicCustom": ["text", "second"]
            })
        );
        assert_eq!(server.join().unwrap().len(), 2);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn works_when_the_host_already_runs_tokio() {
        let (base, server) = fixture_server(1);
        let package = package();
        let mut runtime = load(&package);
        runtime.enable().expect("enable HTTP fixture");
        let base = runtime
            .value_from_json(&json!(base))
            .expect("base argument");
        let result = runtime
            .call_source("one", &[base])
            .expect("run from Tokio host");
        assert_eq!(runtime.value_to_json(&result).expect("read result"), 200);
        let seen = server.join().expect("fixture server joined");
        assert_eq!(seen.len(), 1);
    }
}
