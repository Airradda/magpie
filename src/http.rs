//! Grayjay's synchronous `Http` package for plugin scripts.
//!
//! The package runs `wreq` on a private worker thread. QuickJS keeps the
//! synchronous API used by Grayjay plugins, while callers already running in
//! Tokio do not nest a runtime. Every package instance owns its permission,
//! credential, cookie, and custom-client state.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use rquickjs::{Ctx, Exception, Function};
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};
use url::Url;
use wreq::{Client, Method};

use crate::runtime::PluginPackage;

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
}

impl HttpOptions {
    /// Start with the supplied Grayjay `allowUrls` entries and no credentials.
    pub fn new(allow_urls: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allow_urls: allow_urls.into_iter().map(Into::into).collect(),
            authentication: HttpAuthentication::default(),
            max_redirects: 10,
            request_timeout: Duration::from_secs(30),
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
    bridge: Arc<HttpBridge>,
}

impl HttpPackage {
    /// Create an isolated package instance for one plugin.
    pub fn new(options: HttpOptions) -> Result<Self, HttpError> {
        Ok(Self {
            bridge: Arc::new(HttpBridge::start(options)?),
        })
    }
}

impl PluginPackage for HttpPackage {
    fn install<'js>(&self, ctx: &Ctx<'js>) -> rquickjs::Result<()> {
        let bridge = Arc::clone(&self.bridge);
        let call = Function::new(ctx.clone(), move |ctx: Ctx<'_>, input: String| {
            bridge
                .call(&input)
                .map_err(|error| Exception::throw_message(&ctx, &error))
        })?;
        ctx.globals().set("__magpieHttpCall", call)?;
        ctx.eval(HTTP_SHIM)
    }
}

/// Native failures reported to plugin JavaScript as `Error` messages.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("could not start the HTTP worker: {0}")]
    WorkerStart(String),
}

struct HttpBridge {
    sender: Sender<WorkerCall>,
}

struct WorkerCall {
    input: JsonValue,
    reply: Sender<Result<JsonValue, String>>,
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

    fn call(&self, input: &str) -> Result<String, String> {
        let input = serde_json::from_str(input)
            .map_err(|error| format!("invalid Http bridge request: {error}"))?;
        let (reply, response) = mpsc::channel();
        self.sender
            .send(WorkerCall { input, reply })
            .map_err(|_| "the HTTP worker has stopped".to_owned())?;
        let result = response
            .recv()
            .map_err(|_| "the HTTP worker stopped before responding".to_owned())??;
        serde_json::to_string(&result)
            .map_err(|error| format!("could not encode HTTP response: {error}"))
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
    let client = match Client::builder().no_proxy().build() {
        Ok(client) => client,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let mut worker = HttpWorker::new(options, client);
    while let Ok(call) = receiver.recv() {
        let result = worker.handle(call.input, &runtime);
        let _ = call.reply.send(result);
    }
}

struct HttpWorker {
    options: HttpOptions,
    client: Client,
    clients: BTreeMap<u64, ClientState>,
    next_client_id: u64,
}

#[derive(Clone)]
struct ClientState {
    use_auth: bool,
    default_headers: BTreeMap<String, String>,
    cookies: BTreeMap<String, BTreeMap<String, String>>,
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
                options.authentication.cookies.clone()
            } else {
                BTreeMap::new()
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
    ) -> Result<JsonValue, String> {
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
                let source = self
                    .clients
                    .get(&if use_auth { 1 } else { 0 })
                    .cloned()
                    .ok_or_else(|| "default HTTP client is unavailable".to_owned())?;
                let client_id = self.next_client_id;
                self.next_client_id = self
                    .next_client_id
                    .checked_add(1)
                    .ok_or_else(|| "HTTP client IDs are exhausted".to_owned())?;
                self.clients.insert(client_id, source);
                Ok(json!({ "clientId": client_id }))
            }
            BridgeCommand::SetDefaultHeaders { client_id, headers } => {
                let state = self.client_mut(client_id)?;
                for (name, value) in headers {
                    set_header(&mut state.default_headers, name, value);
                }
                Ok(JsonValue::Null)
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
                Ok(JsonValue::Null)
            }
            BridgeCommand::SetTimeout {
                client_id,
                timeout_ms,
            } => {
                let state = self.client_mut(client_id)?;
                state.timeout = Some(Duration::from_millis(timeout_ms));
                Ok(JsonValue::Null)
            }
            BridgeCommand::ResetAuthCookies { client_id } => {
                let use_auth = self.client_mut(client_id)?.use_auth;
                self.client_mut(client_id)?.cookies = if use_auth {
                    self.options.authentication.cookies.clone()
                } else {
                    BTreeMap::new()
                };
                Ok(JsonValue::Null)
            }
            BridgeCommand::ClearOtherCookies { client_id } => {
                let state = self.client_mut(client_id)?;
                if !state.use_auth {
                    state.cookies.clear();
                }
                Ok(JsonValue::Null)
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
    ) -> Result<JsonValue, String> {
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
            let timeout = state.timeout.unwrap_or(self.options.request_timeout);
            let mut builder = self
                .client
                .request(current_method.clone(), current_url.as_str())
                .timeout(timeout);
            for (name, value) in &headers {
                builder = builder.header(name.as_str(), value.as_str());
            }
            if let Some(body) = &current_body {
                builder = builder.body(body.clone());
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
            let body_bytes = runtime
                .block_on(response.bytes())
                .map_err(|error| format!("could not read HTTP response body: {error}"))?;
            self.update_cookies(&mut state, &current_url, &response_headers);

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
                let next_url = current_url.join(&location).map_err(|error| {
                    format!("invalid redirect destination {location:?}: {error}")
                })?;
                ensure_allowed(&next_url, &self.options.allow_urls)?;
                if !same_origin(&current_url, &next_url) {
                    remove_sensitive_headers(&mut carry_headers);
                }
                if status.as_u16() == 303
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

            self.clients.insert(client_id, state);
            return Ok(json!({
                "url": response_url,
                "code": status.as_u16(),
                "body": if bytes {
                    JsonValue::Array(body_bytes.iter().copied().map(JsonValue::from).collect())
                } else {
                    JsonValue::String(String::from_utf8_lossy(&body_bytes).into_owned())
                },
                "headers": response_headers,
                "isOk": status.is_success(),
            }));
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
        if state.use_auth {
            for (domain, values) in &self.options.authentication.headers {
                if domain_matches(host, domain) {
                    for (name, value) in values {
                        set_header(headers, name.clone(), value.clone());
                    }
                }
            }
        }
        if state.apply_cookies {
            let mut cookies = BTreeMap::new();
            for (domain, values) in &state.cookies {
                if domain_matches(host, domain) {
                    cookies.extend(values.clone());
                }
            }
            if !cookies.is_empty() {
                let generated = cookies
                    .into_iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect::<Vec<_>>()
                    .join("; ");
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
        if !state.update_cookies {
            return;
        }
        let Some(origin_host) = url.host_str() else {
            return;
        };
        for value in headers.get("set-cookie").into_iter().flatten() {
            let Some((name, value, domain)) = parse_set_cookie(value, origin_host) else {
                continue;
            };
            let cookies = state.cookies.entry(domain).or_default();
            if state.allow_new_cookies || cookies.contains_key(&name) {
                cookies.insert(name, value);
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

fn parse_set_cookie(value: &str, origin_host: &str) -> Option<(String, String, String)> {
    let mut parts = value.split(';');
    let (name, cookie_value) = parts.next()?.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let domain = parts
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(key, value)| key.eq_ignore_ascii_case("domain").then(|| value.trim()))
        .unwrap_or(origin_host)
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if domain.is_empty() {
        return None;
    }
    Some((
        name.to_owned(),
        cookie_value.trim().to_owned(),
        format!(".{domain}"),
    ))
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
    const invoke = command => JSON.parse(__magpieHttpCall(JSON.stringify(command)));
    const response = (raw, bytes) => {
        if (bytes) {
            raw.body = Uint8Array.from(raw.body);
        }
        return raw;
    };
    const request = (clientId, method, url, headers, body, bytes) =>
        response(invoke({ kind: "request", clientId, method, url, headers: headers || {}, body, bytes }), bytes);
    const bytesBody = body => {
        if (typeof body === "string") return body;
        if (body instanceof ArrayBuffer) return Array.from(new Uint8Array(body));
        if (ArrayBuffer.isView(body)) return Array.from(new Uint8Array(body.buffer, body.byteOffset, body.byteLength));
        if (Array.isArray(body)) return body;
        throw new TypeError("HTTP request body must be a string, Uint8Array, or byte array");
    };
    const customClient = clientId => ({
        request(method, url, headers = {}, useBytes = false) {
            return request(clientId, method, url, headers, null, useBytes);
        },
        requestWithBody(method, url, body, headers = {}, useBytes = false) {
            return request(clientId, method, url, headers, bytesBody(body), useBytes);
        },
        GET(url, headers = {}, useBytes = false) {
            return request(clientId, "GET", url, headers, null, useBytes);
        },
        POST(url, body, headers = {}, useBytes = false) {
            return request(clientId, "POST", url, headers, bytesBody(body), useBytes);
        },
        setDefaultHeaders(headers) {
            invoke({ kind: "setDefaultHeaders", clientId, headers: headers || {} });
        },
        setDoApplyCookies(enabled) {
            invoke({ kind: "setCookiePolicy", clientId, setting: "apply", enabled: !!enabled });
        },
        setDoUpdateCookies(enabled) {
            invoke({ kind: "setCookiePolicy", clientId, setting: "update", enabled: !!enabled });
        },
        setDoAllowNewCookies(enabled) {
            invoke({ kind: "setCookiePolicy", clientId, setting: "allowNew", enabled: !!enabled });
        },
        setTimeout(timeoutMs) {
            if (!Number.isSafeInteger(timeoutMs) || timeoutMs < 0) {
                throw new TypeError("HTTP timeout must be a non-negative integer");
            }
            invoke({ kind: "setTimeout", clientId, timeoutMs });
        },
        resetAuthCookies() {
            invoke({ kind: "resetAuthCookies", clientId });
        },
        clearOtherCookies() {
            invoke({ kind: "clearOtherCookies", clientId });
        },
    });
    const unauthenticated = customClient(0);
    const authenticated = customClient(1);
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
            return customClient(invoke({ kind: "newClient", useAuth: !!useAuth }).clientId);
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
    };

    use serde_json::json;

    use super::{HttpAuthentication, HttpOptions, HttpPackage};
    use crate::runtime::PluginRuntime;

    #[derive(Debug)]
    struct SeenRequest {
        target: String,
        headers: String,
        body: Vec<u8>,
    }

    fn fixture_server(requests: usize) -> (String, thread::JoinHandle<Vec<SeenRequest>>) {
        let listener = TcpListener::bind("0.0.0.0:0").expect("bind HTTP fixture");
        let port = listener.local_addr().expect("fixture address").port();
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().expect("fixture request");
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
                    "/text" => b"HTTP/1.1 200 OK\r\nX-Result: text\r\nSet-Cookie: session=updated; Domain=127.0.0.1\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(),
                    "/binary" => b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\n\x00\x7f\xff".to_vec(),
                    "/redirect-auth" => b"HTTP/1.1 302 Found\r\nLocation: /auth-check\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    "/redirect-cross-origin" => format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.2:{port}/cross-origin-check\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes(),
                    _ => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec(),
                };
                stream.write_all(&response).expect("fixture response");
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
                    .find_map(|line| line.split_once(':'))
                    .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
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
        HttpPackage::new(options).expect("start HTTP package")
    }

    const SCRIPT: &str = r#"
        source.enable = function () {};
        source.disable = function () {};
        source.exercise = function (base) {
            const text = http.GET(base + "/text", { "X-Plugin": "fixture" }, true);
            const binary = http.GET(base + "/binary", {}, false, true);
            const license = http.POST(base + "/license", new Uint8Array([1, 2, 3]), {}, false, true);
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
            return http.GET(base + "/redirect-cross-origin", {}, true);
        };
        source.one = function (base) {
            return http.GET(base + "/text", {}, true).code;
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
    fn quickjs_http_uses_host_auth_cookies_headers_and_binary_responses() {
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
        assert_eq!(result["text"]["headers"]["x-result"][0], "text");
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
        assert!(seen[0].headers.contains("authorization: bearer host-token"));
        assert!(seen[0].headers.contains("cookie: auth=host-cookie"));
        assert!(seen[0].headers.contains("x-plugin: fixture"));
        assert_eq!(seen[2].body, vec![1, 2, 3]);
        assert!(seen[3].headers.contains("authorization: bearer host-token"));
        assert!(seen[5].headers.contains("x-client: separate"));
        assert!(
            seen[5]
                .headers
                .contains("cookie: auth=host-cookie; session=updated")
        );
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
