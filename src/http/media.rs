//! Bounded, synchronous media GETs on the plugin owner thread.
mod download;
mod hls;
pub use download::DownloadError;

use super::{HttpBridge, HttpPackage, WorkerReply, parse_allowed_url};
use crate::runtime::{PluginError, PluginRuntime, PluginValue};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error(transparent)]
    Plugin(#[from] PluginError),
    #[error("media package belongs to another plugin")]
    WrongOwner,
    #[error("invalid media request modifier result")]
    InvalidModifier,
    #[error("media URL is not permitted")]
    Denied,
    #[error("media transport failed: {0}")]
    Transport(String),
}

#[derive(Deserialize)]
struct Request {
    url: String,
    headers: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct MediaResponse {
    pub url: String,
    #[serde(rename = "code")]
    pub status: u16,
    pub headers: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    pub body: Vec<u8>,
}

/// One selected media source. Dropping the session releases its JS reference
/// and closes the private worker channel before the runtime can be unloaded.
pub struct MediaSession<'a> {
    runtime: &'a PluginRuntime,
    modifier: Option<PluginValue<'a>>,
    worker: HttpBridge,
    allowed: Vec<String>,
    response_limit: usize,
}

impl HttpPackage {
    /// Resolve a provider factory once per source, or retain its inline modifier.
    /// Host login credentials are deliberately excluded from media requests.
    pub fn media_session<'a>(
        &self,
        runtime: &'a PluginRuntime,
        source: &PluginValue<'a>,
    ) -> Result<MediaSession<'a>, MediaError> {
        if runtime.plugin_id() != self.plugin_id {
            return Err(MediaError::WrongOwner);
        }
        let modifier = match runtime.call_method(source, "getRequestModifier", &[]) {
            Ok(value) => Some(value),
            Err(PluginError::MissingMethod { .. }) => {
                runtime.property(source, "requestModifier")?
            }
            Err(e) => return Err(e.into()),
        };
        let mut options = self.options.clone();
        options.authentication = Default::default();
        options.allow_all_response_headers = true;
        let worker =
            HttpBridge::start(options).map_err(|e| MediaError::Transport(e.to_string()))?;
        Ok(MediaSession {
            runtime,
            modifier,
            worker,
            allowed: self.options.allow_urls.clone(),
            response_limit: self.options.max_response_bytes,
        })
    }
}

impl MediaSession<'_> {
    /// Fetch a manifest, segment, subtitle, direct file or download chunk.
    /// Only the URL and optional Range are exposed to the modifier.
    pub fn get(&self, url: &str, range: Option<&str>) -> Result<MediaResponse, MediaError> {
        let original = parse_allowed_url(url, &self.allowed).map_err(|_| MediaError::Denied)?;
        if !original.username().is_empty() || original.password().is_some() {
            return Err(MediaError::Denied);
        }
        let mut request = Request {
            url: url.to_owned(),
            headers: BTreeMap::new(),
        };
        if let Some(range) = range {
            request.headers.insert("Range".into(), range.into());
        }
        if let Some(modifier) = &self.modifier {
            let args = [
                self.runtime.value_from_json(&json!(url))?,
                self.runtime.value_from_json(&json!(request.headers))?,
            ];
            let value = self.runtime.call_method(modifier, "modifyRequest", &args)?;
            request = serde_json::from_value(self.runtime.value_to_json(&value)?)
                .map_err(|_| MediaError::InvalidModifier)?;
        }
        let target =
            parse_allowed_url(&request.url, &self.allowed).map_err(|_| MediaError::Denied)?;
        if (original.scheme() == "https" && target.scheme() != "https")
            || !target.username().is_empty()
            || target.password().is_some()
        {
            return Err(MediaError::Denied);
        }
        for key in request.headers.keys() {
            if matches!(
                key.to_ascii_lowercase().as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "proxy-authorization"
                    | "connection"
                    | "upgrade"
            ) {
                return Err(MediaError::InvalidModifier);
            }
        }
        if range.is_some() {
            super::set_header(
                &mut request.headers,
                "Accept-Encoding".into(),
                "identity".into(),
            );
        }
        let reply = self
            .worker
            .invoke(json!({
                "kind":"request", "clientId":0, "method":"GET", "url":target.as_str(),
                "headers":request.headers, "bytes":true
            }))
            .map_err(MediaError::Transport)?;
        let invalid = || MediaError::Transport("invalid HTTP worker response".into());
        let WorkerReply::Json(meta, Some(body)) = reply else {
            return Err(invalid());
        };
        let mut response: MediaResponse = serde_json::from_value(meta).map_err(|_| invalid())?;
        response.headers.retain(|name, _| {
            matches!(
                name.as_str(),
                "content-type"
                    | "content-length"
                    | "content-range"
                    | "accept-ranges"
                    | "content-encoding"
                    | "etag"
                    | "last-modified"
                    | "cache-control"
            )
        });
        response.body = body;
        Ok(response)
    }
}
