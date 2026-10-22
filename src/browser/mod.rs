//! Backend-independent browser session contracts.
//!
//! A session belongs to one plugin profile and is intended to live on the UI
//! thread that owns its native WebView. Neither this module nor its traits
//! require `Send` or `Sync`.

use std::{collections::BTreeSet, path::PathBuf};

use serde_json::Value;
use thiserror::Error;
use url::Url;

/// Opens browser sessions. A factory and the sessions it creates may be
/// UI-thread-local.
pub trait BrowserSessionFactory {
    type Session: BrowserSession;

    /// Opens one session for exactly one plugin profile.
    fn open(&mut self, options: BrowserSessionOptions) -> BrowserResult<Self::Session>;
}

/// A browser owned by one plugin profile.
///
/// Implementers report their supported features through [`Self::capabilities`]
/// and return [`BrowserError::Unsupported`] for every unavailable operation.
/// `close` releases the native view and makes all later commands fail with
/// [`BrowserError::Closed`]. It is safe to call more than once.
pub trait BrowserSession {
    fn profile(&self) -> &BrowserProfile;
    fn capabilities(&self) -> BrowserCapabilities;
    fn lifecycle(&self) -> BrowserLifecycle;

    fn navigate(&mut self, request: NavigationRequest) -> BrowserResult<NavigationId>;
    fn cookies(&mut self, query: CookieQuery) -> BrowserResult<Vec<BrowserCookie>>;
    fn set_cookie(&mut self, cookie: BrowserCookie) -> BrowserResult<()>;
    fn delete_cookie(&mut self, key: CookieKey) -> BrowserResult<()>;
    fn evaluate_javascript(
        &mut self,
        request: JavaScriptRequest,
    ) -> BrowserResult<JavaScriptResult>;
    fn set_user_agent(&mut self, user_agent: UserAgent) -> BrowserResult<()>;
    fn start_request_observation(
        &mut self,
        options: RequestObservationOptions,
    ) -> BrowserResult<ObserverId>;
    fn stop_request_observation(&mut self, observer: ObserverId) -> BrowserResult<()>;

    /// Returns the next browser-domain event without blocking the UI thread.
    fn next_event(&mut self) -> BrowserResult<Option<BrowserEvent>>;

    fn close(&mut self) -> BrowserResult<()>;
}

pub type BrowserResult<T> = Result<T, BrowserError>;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BrowserError {
    #[error("browser session is closed")]
    Closed,
    #[error("browser backend does not support {0:?}")]
    Unsupported(BrowserCapability),
    #[error("browser backend failed: {0}")]
    Backend(String),
    #[error("invalid browser command: {0}")]
    InvalidCommand(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserLifecycle {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserSessionOptions {
    pub profile: BrowserProfile,
    pub user_agent: Option<UserAgent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserProfile {
    /// A stable plugin-owned identifier. It scopes cookies and storage.
    pub plugin_id: PluginProfileId,
    pub storage: ProfileStorage,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginProfileId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileStorage {
    Ephemeral,
    Persistent { data_dir: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BrowserCapabilities(BTreeSet<BrowserCapability>);

impl BrowserCapabilities {
    pub fn new(features: impl IntoIterator<Item = BrowserCapability>) -> Self {
        Self(features.into_iter().collect())
    }

    pub fn supports(&self, feature: BrowserCapability) -> bool {
        self.0.contains(&feature)
    }

    pub fn iter(&self) -> impl Iterator<Item = BrowserCapability> + '_ {
        self.0.iter().copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BrowserCapability {
    Navigation,
    CookieAccess,
    JavaScriptEvaluation,
    UserAgentConfiguration,
    PersistentProfileStorage,
    RequestObservation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationRequest {
    pub url: Url,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NavigationId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAgent(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieQuery {
    /// Restricts the query to cookies applicable to this URL when the backend
    /// supports URL-scoped cookie queries.
    pub url: Option<Url>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<SameSite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieKey {
    pub name: String,
    pub domain: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaScriptRequest {
    pub source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JavaScriptResult {
    Json(Value),
    Undefined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObserverId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestObservationOptions {
    /// The backend may only expose the requested header scope. It must reject
    /// this command when it cannot honor the requested observation contract.
    pub request_headers: HeaderCapture,
    pub response_headers: HeaderCapture,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderCapture {
    None,
    Named(BTreeSet<String>),
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BrowserEvent {
    NavigationStarted {
        navigation: NavigationId,
        url: Url,
    },
    NavigationFinished {
        navigation: NavigationId,
        url: Url,
    },
    NavigationFailed {
        navigation: NavigationId,
        url: Url,
        message: String,
    },
    RequestObserved {
        observer: ObserverId,
        event: RequestEvent,
    },
    Closed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RequestEvent {
    Started(ObservedRequest),
    Finished {
        request: RequestId,
        status: u16,
        response_headers: Vec<Header>,
    },
    Failed {
        request: RequestId,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(pub String);

#[derive(Debug, Clone, PartialEq)]
pub struct ObservedRequest {
    pub id: RequestId,
    pub url: Url,
    pub method: String,
    pub request_headers: Vec<Header>,
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use serde_json::json;

    struct MockBackend {
        capabilities: BrowserCapabilities,
    }

    impl MockBackend {
        fn new(capabilities: impl IntoIterator<Item = BrowserCapability>) -> Self {
            Self {
                capabilities: BrowserCapabilities::new(capabilities),
            }
        }
    }

    impl BrowserSessionFactory for MockBackend {
        type Session = MockSession;

        fn open(&mut self, options: BrowserSessionOptions) -> BrowserResult<Self::Session> {
            if matches!(options.profile.storage, ProfileStorage::Persistent { .. })
                && !self
                    .capabilities
                    .supports(BrowserCapability::PersistentProfileStorage)
            {
                return Err(BrowserError::Unsupported(
                    BrowserCapability::PersistentProfileStorage,
                ));
            }

            Ok(MockSession {
                profile: options.profile,
                capabilities: self.capabilities.clone(),
                cookies: Vec::new(),
                lifecycle: BrowserLifecycle::Open,
                events: VecDeque::new(),
                next_navigation: 1,
            })
        }
    }

    struct MockSession {
        profile: BrowserProfile,
        capabilities: BrowserCapabilities,
        cookies: Vec<BrowserCookie>,
        lifecycle: BrowserLifecycle,
        events: VecDeque<BrowserEvent>,
        next_navigation: u64,
    }

    impl MockSession {
        fn require(&self, capability: BrowserCapability) -> BrowserResult<()> {
            if self.lifecycle == BrowserLifecycle::Closed {
                return Err(BrowserError::Closed);
            }
            if self.capabilities.supports(capability) {
                Ok(())
            } else {
                Err(BrowserError::Unsupported(capability))
            }
        }
    }

    impl BrowserSession for MockSession {
        fn profile(&self) -> &BrowserProfile {
            &self.profile
        }

        fn capabilities(&self) -> BrowserCapabilities {
            self.capabilities.clone()
        }

        fn lifecycle(&self) -> BrowserLifecycle {
            self.lifecycle
        }

        fn navigate(&mut self, request: NavigationRequest) -> BrowserResult<NavigationId> {
            self.require(BrowserCapability::Navigation)?;
            let navigation = NavigationId(self.next_navigation);
            self.next_navigation += 1;
            self.events.push_back(BrowserEvent::NavigationStarted {
                navigation,
                url: request.url,
            });
            Ok(navigation)
        }

        fn cookies(&mut self, _query: CookieQuery) -> BrowserResult<Vec<BrowserCookie>> {
            self.require(BrowserCapability::CookieAccess)?;
            Ok(self.cookies.clone())
        }

        fn set_cookie(&mut self, cookie: BrowserCookie) -> BrowserResult<()> {
            self.require(BrowserCapability::CookieAccess)?;
            self.cookies.push(cookie);
            Ok(())
        }

        fn delete_cookie(&mut self, key: CookieKey) -> BrowserResult<()> {
            self.require(BrowserCapability::CookieAccess)?;
            self.cookies.retain(|cookie| {
                !(cookie.name == key.name && cookie.domain == key.domain && cookie.path == key.path)
            });
            Ok(())
        }

        fn evaluate_javascript(
            &mut self,
            request: JavaScriptRequest,
        ) -> BrowserResult<JavaScriptResult> {
            self.require(BrowserCapability::JavaScriptEvaluation)?;
            if request.source == "document.cookie" {
                Ok(JavaScriptResult::Json(json!("mock-cookie")))
            } else {
                Ok(JavaScriptResult::Undefined)
            }
        }

        fn set_user_agent(&mut self, _user_agent: UserAgent) -> BrowserResult<()> {
            self.require(BrowserCapability::UserAgentConfiguration)
        }

        fn start_request_observation(
            &mut self,
            _options: RequestObservationOptions,
        ) -> BrowserResult<ObserverId> {
            self.require(BrowserCapability::RequestObservation)?;
            Ok(ObserverId(1))
        }

        fn stop_request_observation(&mut self, _observer: ObserverId) -> BrowserResult<()> {
            self.require(BrowserCapability::RequestObservation)
        }

        fn next_event(&mut self) -> BrowserResult<Option<BrowserEvent>> {
            if self.lifecycle == BrowserLifecycle::Closed {
                return Ok(self.events.pop_front());
            }
            Ok(self.events.pop_front())
        }

        fn close(&mut self) -> BrowserResult<()> {
            if self.lifecycle == BrowserLifecycle::Open {
                self.lifecycle = BrowserLifecycle::Closed;
                self.events.push_back(BrowserEvent::Closed);
            }
            Ok(())
        }
    }

    fn options(plugin_id: &str) -> BrowserSessionOptions {
        BrowserSessionOptions {
            profile: BrowserProfile {
                plugin_id: PluginProfileId(plugin_id.into()),
                storage: ProfileStorage::Ephemeral,
            },
            user_agent: None,
        }
    }

    fn cookie(name: &str) -> BrowserCookie {
        BrowserCookie {
            name: name.into(),
            value: "value".into(),
            domain: "example.com".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: Some(SameSite::Lax),
        }
    }

    #[test]
    fn reports_unavailable_capabilities_before_running_commands() {
        let mut backend = MockBackend::new([BrowserCapability::Navigation]);
        let mut session = backend.open(options("youtube")).unwrap();

        assert!(
            !session
                .capabilities()
                .supports(BrowserCapability::RequestObservation)
        );
        assert_eq!(
            session.start_request_observation(RequestObservationOptions {
                request_headers: HeaderCapture::All,
                response_headers: HeaderCapture::All,
            }),
            Err(BrowserError::Unsupported(
                BrowserCapability::RequestObservation
            ))
        );
        assert_eq!(
            session.cookies(CookieQuery {
                url: None,
                name: None,
            }),
            Err(BrowserError::Unsupported(BrowserCapability::CookieAccess))
        );
    }

    #[test]
    fn navigation_javascript_and_events_stay_in_browser_domain() {
        let mut backend = MockBackend::new([
            BrowserCapability::Navigation,
            BrowserCapability::JavaScriptEvaluation,
            BrowserCapability::UserAgentConfiguration,
        ]);
        let mut session = backend.open(options("youtube")).unwrap();
        let url = Url::parse("https://example.com/login").unwrap();

        let navigation = session
            .navigate(NavigationRequest { url: url.clone() })
            .unwrap();
        assert_eq!(
            session.next_event().unwrap(),
            Some(BrowserEvent::NavigationStarted { navigation, url })
        );
        assert_eq!(
            session
                .evaluate_javascript(JavaScriptRequest {
                    source: "document.cookie".into(),
                })
                .unwrap(),
            JavaScriptResult::Json(json!("mock-cookie"))
        );
        session
            .set_user_agent(UserAgent("Magpie test agent".into()))
            .unwrap();
    }

    #[test]
    fn close_is_idempotent_and_rejects_later_commands() {
        let mut backend = MockBackend::new([BrowserCapability::Navigation]);
        let mut session = backend.open(options("youtube")).unwrap();

        session.close().unwrap();
        session.close().unwrap();

        assert_eq!(session.lifecycle(), BrowserLifecycle::Closed);
        assert_eq!(session.next_event().unwrap(), Some(BrowserEvent::Closed));
        assert_eq!(session.next_event().unwrap(), None);
        assert_eq!(
            session.navigate(NavigationRequest {
                url: Url::parse("https://example.com").unwrap(),
            }),
            Err(BrowserError::Closed)
        );
    }

    #[test]
    fn sessions_keep_plugin_profiles_separate() {
        let mut backend = MockBackend::new([BrowserCapability::CookieAccess]);
        let mut youtube = backend.open(options("youtube")).unwrap();
        let mut patreon = backend.open(options("patreon")).unwrap();

        youtube.set_cookie(cookie("youtube-session")).unwrap();

        assert_eq!(
            patreon
                .cookies(CookieQuery {
                    url: None,
                    name: None,
                })
                .unwrap(),
            Vec::<BrowserCookie>::new()
        );
        assert_eq!(
            youtube.profile().plugin_id,
            PluginProfileId("youtube".into())
        );
        assert_eq!(
            patreon.profile().plugin_id,
            PluginProfileId("patreon".into())
        );
    }
}
