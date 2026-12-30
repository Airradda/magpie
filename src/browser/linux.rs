//! Native Linux hooks for a host-owned Wry session.

use super::{PluginProfileId, RequestHeaderScope};
use gtk::glib::{SignalHandlerId, WeakRef, prelude::ObjectExt};
use std::rc::Rc;
use url::Url;
use webkit2gtk::{URIRequestExt, WebViewExt};
use wry::WebViewExtUnix;

/// Observes initial resource requests only. This does not provide redirect
/// coverage or access to headers added later by the network process.
#[must_use = "dropping the observer disconnects it"]
pub struct RequestHeaderObserver {
    _lifetime: Rc<()>,
    view: WeakRef<webkit2gtk::WebView>,
    handler: Option<SignalHandlerId>,
}

impl RequestHeaderObserver {
    /// The host supplies the owner of this WebView, independently of the scope.
    /// Only matching fields are borrowed for the duration of each callback.
    /// Keep the callback host-side and avoid retaining the WebView in it.
    pub fn attach(
        webview: &wry::WebView,
        owner: PluginProfileId,
        scope: RequestHeaderScope,
        on_field: impl Fn(&str, &str) + 'static,
    ) -> Self {
        let view = webview.webview();
        let lifetime = Rc::new(());
        let active = Rc::downgrade(&lifetime);
        let handler = view.connect_resource_load_started(move |_, _, request| {
            let Some(url) = request.uri().and_then(|uri| Url::parse(&uri).ok()) else {
                return;
            };
            let Some(headers) = request.http_headers() else {
                return;
            };
            headers.foreach(|name, value| {
                // Disconnecting a signal cannot stop an in-flight foreach.
                if active.upgrade().is_some() && scope.allows(&owner, &url, name) {
                    on_field(name, value);
                }
            });
        });
        Self {
            _lifetime: lifetime,
            view: view.downgrade(),
            handler: Some(handler),
        }
    }
}

impl Drop for RequestHeaderObserver {
    fn drop(&mut self) {
        if let (Some(view), Some(handler)) = (self.view.upgrade(), self.handler.take()) {
            view.disconnect(handler);
        }
    }
}
