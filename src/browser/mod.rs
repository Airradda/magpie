//! Backend-independent browser session contracts.
//!
//! A session belongs to one plugin profile and is intended to live on the UI
//! thread that owns its native WebView. Neither this module nor its traits
//! require `Send` or `Sync`.

use std::{collections::BTreeSet, path::PathBuf};

use serde_json::Value;
use thiserror::Error;
use url::Url;
mod completion;
mod login;
pub use login::{LoginAttempt, LoginPlan};
#[cfg(target_os = "linux")]
pub mod linux;
pub use completion::LoginRequirements;
mod request_scope;
pub use request_scope::RequestHeaderScope;
#[cfg(target_os = "linux")]
mod profile;
#[cfg(target_os = "linux")]
pub use profile::ProfileLease;

/// Opens browser sessions. A factory and the sessions it creates may be
/// UI-thread-local.
pub trait BrowserSessionFactory {
    type Session: BrowserSession;

    /// Features this factory can honor while opening a session. In particular,
    /// `UserAgentConfiguration` applies to `BrowserSessionOptions::user_agent`.
    fn capabilities(&self) -> BrowserCapabilities;

    /// Opens one session for exactly one plugin profile.
    ///
    /// A factory must reject an unsupported open-time option rather than
    /// silently ignoring it. It must also reject a persistent profile that is
    /// already bound to another open session.
    fn open(&mut self, options: BrowserSessionOptions) -> BrowserResult<Self::Session>;
}

/// A browser owned by one plugin profile.
///
/// Implementers report their supported features through [`Self::capabilities`]
/// and return [`BrowserError::Unsupported`] for every unavailable operation.
/// `close` releases the native view and makes all later commands fail with
/// [`BrowserError::Closed`], except [`Self::close`] and [`Self::next_event`].
/// Repeated `close` calls return `Ok(())` without emitting another event.
/// `next_event` drains the sole `Closed` event, then returns `Ok(None)`.
pub trait BrowserSession {
    fn profile(&self) -> &BrowserProfile;
    fn capabilities(&self) -> BrowserCapabilities;
    fn lifecycle(&self) -> BrowserLifecycle;

    fn navigate(&mut self, request: NavigationRequest) -> BrowserResult<NavigationId>;
    /// Returns cookies matching every supplied query field. A URL-bearing
    /// query requires `CookieUrlFiltering` and must use the backend's native
    /// applicability rules; an implementation must not fall back to its whole
    /// cookie jar when it cannot honor that restriction.
    fn cookies(&mut self, query: CookieQuery) -> BrowserResult<Vec<BrowserCookie>>;
    fn set_cookie(&mut self, cookie: BrowserCookie) -> BrowserResult<()>;
    fn delete_cookie(&mut self, key: CookieKey) -> BrowserResult<()>;
    fn evaluate_javascript(
        &mut self,
        request: JavaScriptRequest,
    ) -> BrowserResult<JavaScriptEvaluationId>;
    fn start_request_observation(
        &mut self,
        options: RequestObservationOptions,
    ) -> BrowserResult<ObserverId>;
    fn stop_request_observation(&mut self, observer: ObserverId) -> BrowserResult<()>;

    /// Returns the next browser-domain event without blocking the UI thread.
    fn next_event(&mut self) -> BrowserResult<Option<BrowserEvent>>;

    /// Releases the native view and emits one `Closed` event.
    ///
    /// Calling this again returns `Ok(())` and leaves the event queue unchanged.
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
    #[error("invalid plugin profile identifier: {0}")]
    InvalidPluginProfileId(String),
    #[error("invalid persistent profile storage: {0}")]
    InvalidPersistentProfileStorage(String),
    #[error("persistent profile is already bound: {0:?}")]
    PersistentProfileInUse(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserLifecycle {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserSessionOptions {
    pub profile: BrowserProfile,
    /// Applied while opening the native WebView. Backends that cannot set it
    /// during construction return `Unsupported(UserAgentConfiguration)`.
    pub user_agent: Option<UserAgent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserProfile {
    /// A stable lowercase ASCII plugin-owned identifier. It scopes cookies and
    /// persistent storage.
    pub plugin_id: PluginProfileId,
    pub storage: ProfileStorage,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginProfileId(pub String);

impl PluginProfileId {
    /// Valid identifiers are non-empty lowercase ASCII file-name components:
    /// `a-z`, `0-9`, `.`, `_`, and `-`. At least one alphanumeric character is
    /// required, so `.` and `..` are rejected. They cannot end in dots or use
    /// Windows reserved device basenames, including with an extension. This
    /// keeps the persistent child-path mapping injective across platforms.
    pub fn validate(&self) -> BrowserResult<()> {
        let basename = self.0.split('.').next().unwrap_or_default();
        let reserved_windows_device = matches!(basename, "con" | "prn" | "aux" | "nul")
            || matches!(basename.as_bytes(), [b'c', b'o', b'm', b'1'..=b'9'])
            || matches!(basename.as_bytes(), [b'l', b'p', b't', b'1'..=b'9']);
        let valid = !self.0.is_empty()
            && !self.0.ends_with('.')
            && self.0.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            })
            && self.0.bytes().any(|byte| byte.is_ascii_alphanumeric())
            && !reserved_windows_device;
        if valid {
            Ok(())
        } else {
            Err(BrowserError::InvalidPluginProfileId(self.0.clone()))
        }
    }
}

impl BrowserProfile {
    /// Resolves the plugin-owned child directory requested for persistent
    /// storage. Native factories must canonicalize the root and claim the
    /// resulting directory exclusively while the session is open.
    pub fn persistent_data_dir(&self) -> BrowserResult<Option<PathBuf>> {
        let ProfileStorage::Persistent { root_dir } = &self.storage else {
            return Ok(None);
        };
        self.plugin_id.validate()?;
        if !root_dir.is_absolute() {
            return Err(BrowserError::InvalidPersistentProfileStorage(format!(
                "persistent root must be absolute: {}",
                root_dir.display()
            )));
        }
        Ok(Some(root_dir.join(&self.plugin_id.0)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileStorage {
    Ephemeral,
    /// The factory derives a child directory from `PluginProfileId`.
    Persistent {
        root_dir: PathBuf,
    },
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
    /// Honors `CookieQuery::url` with the native backend's cookie applicability
    /// rules. This capability is meaningful only together with `CookieAccess`.
    CookieUrlFiltering,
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
    /// Restricts the query to cookies applicable to this URL. A query with a
    /// URL requires `BrowserCapability::CookieUrlFiltering`; a backend that
    /// cannot honor it returns `Unsupported(CookieUrlFiltering)` rather than
    /// returning an unfiltered jar.
    pub url: Option<Url>,
    /// Restricts results to this exact cookie name when present.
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

/// Identifies a JavaScript evaluation initiated by one session. IDs are never
/// reused during that session's lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JavaScriptEvaluationId(pub u64);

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

impl HeaderCapture {
    /// Tests an HTTP field name using ASCII case-insensitive matching, as HTTP
    /// field names require. `All` matches every name and `None` matches none.
    pub fn matches(&self, field_name: &str) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Named(names) => names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(field_name)),
        }
    }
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
    JavaScriptFinished {
        evaluation: JavaScriptEvaluationId,
        result: JavaScriptResult,
    },
    JavaScriptFailed {
        evaluation: JavaScriptEvaluationId,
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
    use std::{
        cell::RefCell,
        collections::{BTreeMap, BTreeSet, VecDeque},
        rc::Rc,
    };

    use super::*;
    use serde_json::json;

    struct MockBackend {
        capabilities: BrowserCapabilities,
        persistent_profile_claims: Rc<RefCell<BTreeSet<PathBuf>>>,
    }

    impl MockBackend {
        fn new(capabilities: impl IntoIterator<Item = BrowserCapability>) -> Self {
            Self {
                capabilities: BrowserCapabilities::new(capabilities),
                persistent_profile_claims: Rc::default(),
            }
        }
    }

    impl BrowserSessionFactory for MockBackend {
        type Session = MockSession;

        fn capabilities(&self) -> BrowserCapabilities {
            self.capabilities.clone()
        }

        fn open(&mut self, options: BrowserSessionOptions) -> BrowserResult<Self::Session> {
            options.profile.plugin_id.validate()?;
            if options.user_agent.is_some()
                && !self
                    .capabilities
                    .supports(BrowserCapability::UserAgentConfiguration)
            {
                return Err(BrowserError::Unsupported(
                    BrowserCapability::UserAgentConfiguration,
                ));
            }
            if matches!(options.profile.storage, ProfileStorage::Persistent { .. })
                && !self
                    .capabilities
                    .supports(BrowserCapability::PersistentProfileStorage)
            {
                return Err(BrowserError::Unsupported(
                    BrowserCapability::PersistentProfileStorage,
                ));
            }

            let persistent_profile_claim = options.profile.persistent_data_dir()?;
            if let Some(path) = &persistent_profile_claim {
                if !self
                    .persistent_profile_claims
                    .borrow_mut()
                    .insert(path.clone())
                {
                    return Err(BrowserError::PersistentProfileInUse(path.clone()));
                }
            }

            Ok(MockSession {
                profile: options.profile,
                user_agent: options.user_agent,
                capabilities: self.capabilities.clone(),
                cookies: Vec::new(),
                url_cookie_results: BTreeMap::new(),
                lifecycle: BrowserLifecycle::Open,
                events: VecDeque::new(),
                next_navigation: 1,
                next_javascript_evaluation: 1,
                pending_javascript: BTreeSet::new(),
                next_observer: 1,
                observers: BTreeSet::new(),
                persistent_profile_claim,
                persistent_profile_claims: Rc::clone(&self.persistent_profile_claims),
            })
        }
    }

    struct MockSession {
        profile: BrowserProfile,
        user_agent: Option<UserAgent>,
        capabilities: BrowserCapabilities,
        cookies: Vec<BrowserCookie>,
        /// Canned native URL-filtered responses. The mock deliberately does
        /// not implement cookie applicability rules itself.
        url_cookie_results: BTreeMap<Url, Vec<BrowserCookie>>,
        lifecycle: BrowserLifecycle,
        events: VecDeque<BrowserEvent>,
        next_navigation: u64,
        next_javascript_evaluation: u64,
        pending_javascript: BTreeSet<JavaScriptEvaluationId>,
        next_observer: u64,
        observers: BTreeSet<ObserverId>,
        persistent_profile_claim: Option<PathBuf>,
        persistent_profile_claims: Rc<RefCell<BTreeSet<PathBuf>>>,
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

        fn release_persistent_profile_claim(&mut self) {
            if let Some(path) = self.persistent_profile_claim.take() {
                self.persistent_profile_claims.borrow_mut().remove(&path);
            }
        }

        fn complete_javascript(
            &mut self,
            evaluation: JavaScriptEvaluationId,
            result: Result<JavaScriptResult, String>,
        ) {
            if self.lifecycle == BrowserLifecycle::Open
                && self.pending_javascript.remove(&evaluation)
            {
                self.events.push_back(match result {
                    Ok(result) => BrowserEvent::JavaScriptFinished { evaluation, result },
                    Err(message) => BrowserEvent::JavaScriptFailed {
                        evaluation,
                        message,
                    },
                });
            }
        }

        fn queue_request_observed(&mut self, observer: ObserverId, event: RequestEvent) {
            if self.lifecycle == BrowserLifecycle::Open && self.observers.contains(&observer) {
                self.events
                    .push_back(BrowserEvent::RequestObserved { observer, event });
            }
        }
    }

    impl Drop for MockSession {
        fn drop(&mut self) {
            self.release_persistent_profile_claim();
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

        fn cookies(&mut self, query: CookieQuery) -> BrowserResult<Vec<BrowserCookie>> {
            self.require(BrowserCapability::CookieAccess)?;
            let cookies = match query.url {
                Some(url) => {
                    self.require(BrowserCapability::CookieUrlFiltering)?;
                    self.url_cookie_results
                        .get(&url)
                        .cloned()
                        .unwrap_or_default()
                }
                None => self.cookies.clone(),
            };
            Ok(cookies
                .into_iter()
                .filter(|cookie| query.name.as_ref().is_none_or(|name| cookie.name == *name))
                .collect())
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
            _request: JavaScriptRequest,
        ) -> BrowserResult<JavaScriptEvaluationId> {
            self.require(BrowserCapability::JavaScriptEvaluation)?;
            let evaluation = JavaScriptEvaluationId(self.next_javascript_evaluation);
            self.next_javascript_evaluation += 1;
            self.pending_javascript.insert(evaluation);
            Ok(evaluation)
        }

        fn start_request_observation(
            &mut self,
            _options: RequestObservationOptions,
        ) -> BrowserResult<ObserverId> {
            self.require(BrowserCapability::RequestObservation)?;
            let observer = ObserverId(self.next_observer);
            self.next_observer += 1;
            self.observers.insert(observer);
            Ok(observer)
        }

        fn stop_request_observation(&mut self, observer: ObserverId) -> BrowserResult<()> {
            self.require(BrowserCapability::RequestObservation)?;
            if !self.observers.remove(&observer) {
                return Err(BrowserError::InvalidCommand(format!(
                    "request observer {} is not active",
                    observer.0
                )));
            }
            self.events.retain(|event| {
                !matches!(event, BrowserEvent::RequestObserved { observer: queued, .. } if *queued == observer)
            });
            Ok(())
        }

        fn next_event(&mut self) -> BrowserResult<Option<BrowserEvent>> {
            Ok(self.events.pop_front())
        }

        fn close(&mut self) -> BrowserResult<()> {
            if self.lifecycle == BrowserLifecycle::Open {
                self.lifecycle = BrowserLifecycle::Closed;
                self.pending_javascript.clear();
                self.observers.clear();
                self.events.clear();
                self.release_persistent_profile_claim();
                self.events.push_back(BrowserEvent::Closed);
            }
            Ok(())
        }
    }

    #[test]
    fn login_checks_capabilities_before_navigation() {
        use BrowserCapability::*;
        let plan = || {
            LoginPlan::prepare(
                options("alpha").profile,
                &serde_json::json!({
                    "loginUrl":"https://example.test/login",
                    "cookiesToFind":["SID"],
                    "domainHeadersToFind":{"example.test":["X-Test"]}
                }),
                |_| true,
            )
            .unwrap()
        };
        let mut backend = MockBackend::new([Navigation, CookieAccess]);
        assert!(matches!(
            plan().open(&mut backend),
            Err(BrowserError::Unsupported(CookieUrlFiltering))
        ));
        let mut backend = MockBackend::new([Navigation, CookieAccess, CookieUrlFiltering]);
        assert!(matches!(
            plan().open(&mut backend),
            Err(BrowserError::Unsupported(RequestObservation))
        ));
        let mut backend = MockBackend::new([
            Navigation,
            CookieAccess,
            CookieUrlFiltering,
            RequestObservation,
        ]);
        let (mut session, request, requirements) = plan().open(&mut backend).unwrap();
        assert!(session.next_event().unwrap().is_none());
        assert!(!requirements.is_satisfied());
        assert_eq!(request.url.path(), "/login");
        session.close().unwrap();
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

    #[test]
    fn login_setup_precedes_navigation_and_releases_profile() {
        use BrowserCapability::*;
        let root = tempfile::tempdir().unwrap();
        let plan = || {
            let mut profile = options("alpha").profile;
            profile.storage = ProfileStorage::Persistent {
                root_dir: root.path().to_owned(),
            };
            LoginPlan::prepare(
                profile,
                &serde_json::json!({
                    "loginUrl":"https://example.test/login",
                    "completionUrl":"https://example.test/done"
                }),
                |_| true,
            )
            .unwrap()
        };
        let mut backend = MockBackend::new([Navigation, PersistentProfileStorage]);
        assert!(
            plan()
                .start(&mut backend, |_| Err::<(), _>(BrowserError::Closed))
                .is_err()
        );
        assert!(backend.persistent_profile_claims.borrow().is_empty());
        let mut attempt = plan()
            .start(&mut backend, |session| {
                assert!(session.next_event()?.is_none());
                Ok(())
            })
            .unwrap();
        let id = attempt.navigation;
        assert!(
            matches!(attempt.session().next_event().unwrap(),Some(BrowserEvent::NavigationStarted{navigation,..}) if navigation==id)
        );
        attempt.cancel().unwrap();
        assert!(backend.persistent_profile_claims.borrow().is_empty());
        drop(plan().start(&mut backend, |_| Ok(())).unwrap());
        assert!(backend.persistent_profile_claims.borrow().is_empty());
    }
    #[test]
    fn login_counts_only_approved_current_navigation_finishes() {
        let mut backend = MockBackend::new([BrowserCapability::Navigation]);
        let plan = LoginPlan::prepare(
            options("alpha").profile,
            &serde_json::json!({
                "loginUrl":"https://example.test/login",
                "completionUrl":"https://example.test/done?*"
            }),
            |_| true,
        )
        .unwrap();
        let mut attempt = plan.start(&mut backend, |_| Ok(())).unwrap();
        let url = Url::parse("https://example.test/done?code=fixture").unwrap();
        let first = attempt.navigation;
        let start = |navigation| BrowserEvent::NavigationStarted {
            navigation,
            url: url.clone(),
        };
        let finish = |navigation| BrowserEvent::NavigationFinished {
            navigation,
            url: url.clone(),
        };
        let second = NavigationId(first.0 + 1);
        let third = NavigationId(first.0 + 2);
        let fourth = NavigationId(first.0 + 3);
        attempt.session().events.extend([
            start(second),
            finish(first),
            BrowserEvent::NavigationFailed {
                navigation: second,
                url: url.clone(),
                message: String::new(),
            },
            finish(second),
            start(third),
            finish(third),
            finish(third),
            start(fourth),
            finish(fourth),
        ]);
        let mut approvals = 0;
        while let Some(event) = attempt
            .next_event(|_| {
                approvals += 1;
                approvals == 2
            })
            .unwrap()
        {
            assert_eq!(attempt.requirements.is_satisfied(), event == finish(fourth));
        }
        assert_eq!(approvals, 2);
        assert!(attempt.requirements.is_satisfied());
    }
    #[test]
    fn login_cookie_evidence_requires_an_approved_filtered_query() {
        use BrowserCapability::*;
        let mut backend = MockBackend::new([Navigation, CookieAccess, CookieUrlFiltering]);
        let plan = LoginPlan::prepare(
            options("alpha").profile,
            &serde_json::json!({
                "loginUrl":"https://example.com/login", "cookiesToFind":["SID"]
            }),
            |_| true,
        )
        .unwrap();
        let mut attempt = plan.start(&mut backend, |_| Ok(())).unwrap();
        let url = Url::parse("https://example.com/account").unwrap();
        attempt.session().cookies.push(cookie("SID"));
        attempt
            .session()
            .url_cookie_results
            .insert(url.clone(), vec![cookie("SID")]);
        attempt
            .check_cookies(&url.join("/public").unwrap(), |_| true)
            .unwrap();
        assert!(attempt.check_cookies(&url, |_| false).is_err());
        assert!(
            attempt
                .check_cookies(&Url::parse("http://example.com/account").unwrap(), |_| true)
                .is_err()
        );
        assert!(!attempt.requirements.is_satisfied());
        attempt
            .check_cookies(&url, |candidate| candidate == &url)
            .unwrap();
        assert!(attempt.requirements.is_satisfied());
        attempt.session().close().unwrap();
        assert_eq!(
            attempt.check_cookies(&url, |_| true),
            Err(BrowserError::Closed)
        );
    }
    #[test]
    fn login_header_evidence_requires_the_selected_observer_and_origin() {
        use BrowserCapability::*;
        let config = serde_json::json!({
            "loginUrl":"https://example.com/login","headersToFind":["Authorization"],
            "domainHeadersToFind":{"example.com":["X-Test"]}
        });
        let profile = options("alpha").profile;
        let url = Url::parse("https://example.com/login").unwrap();
        let scope =
            RequestHeaderScope::from_authentication(profile.plugin_id.clone(), &url, &config)
                .unwrap();
        let mut backend = MockBackend::new([Navigation, RequestObservation]);
        let mut attempt = LoginPlan::prepare(profile, &config, |_| true)
            .unwrap()
            .start(&mut backend, |_| Ok(()))
            .unwrap();
        attempt.next_event(|_| false).unwrap();
        attempt.set_header_source(Some((ObserverId(1), scope)));
        let mut send = |id, origin: &str, name: &str, value: &str| {
            attempt
                .session()
                .events
                .push_back(BrowserEvent::RequestObserved {
                    observer: ObserverId(id),
                    event: RequestEvent::Started(ObservedRequest {
                        id: RequestId("fixture".into()),
                        url: Url::parse(origin).unwrap(),
                        method: "GET".into(),
                        request_headers: vec![Header {
                            name: name.into(),
                            value: value.into(),
                        }],
                    }),
                });
            attempt.next_event(|_| false).unwrap();
            attempt.requirements.is_satisfied()
        };
        assert!(!send(1, url.as_str(), "X-Test", "fixture"));
        assert!(!send(2, url.as_str(), "Authorization", "fixture"));
        assert!(!send(1, "https://other.test", "Authorization", "fixture"));
        assert!(!send(1, url.as_str(), "authorization", " undefined "));
        assert!(!send(1, url.as_str(), "Authorization", " "));
        assert!(send(1, url.as_str(), "authorization", "fixture"));
    }
    #[test]
    fn login_requires_matching_observer_origin_pairs() {
        use BrowserCapability::*;
        let config = serde_json::json!({
            "loginUrl":"https://example.com/login","headersToFind":["Authorization"],
            "domainHeadersToFind":{"example.com":["X-Test"],"api.example.com":["X-Api"]}
        });
        let profile = options("alpha").profile;
        let url = Url::parse("https://example.com/login").unwrap();
        let scope =
            RequestHeaderScope::from_authentication(profile.plugin_id.clone(), &url, &config)
                .unwrap();
        let api = Url::parse("https://api.example.com").unwrap();
        let api_scope =
            RequestHeaderScope::from_authentication(profile.plugin_id.clone(), &api, &config)
                .unwrap();
        let mut backend = MockBackend::new([Navigation, RequestObservation]);
        let mut attempt = LoginPlan::prepare(profile, &config, |_| true)
            .unwrap()
            .start(&mut backend, |_| Ok(()))
            .unwrap();
        attempt.next_event(|_| false).unwrap();
        attempt.set_header_sources([(ObserverId(1), scope), (ObserverId(2), api_scope)]);
        let mut send = |id, origin: &str, name: &str, value: &str| {
            attempt
                .session()
                .events
                .push_back(BrowserEvent::RequestObserved {
                    observer: ObserverId(id),
                    event: RequestEvent::Started(ObservedRequest {
                        id: RequestId("fixture".into()),
                        url: Url::parse(origin).unwrap(),
                        method: "GET".into(),
                        request_headers: vec![Header {
                            name: name.into(),
                            value: value.into(),
                        }],
                    }),
                });
            attempt.next_event(|_| false).unwrap();
            attempt.requirements.is_satisfied()
        };
        assert!(!send(1, url.as_str(), "X-Test", "fixture"));
        assert!(!send(2, url.as_str(), "Authorization", "fixture"));
        assert!(!send(1, "https://other.test", "Authorization", "fixture"));
        assert!(!send(1, url.as_str(), "authorization", " undefined "));
        assert!(!send(1, url.as_str(), "Authorization", " "));
        assert!(!send(1, url.as_str(), "authorization", "fixture"));
        assert!(!send(1, api.as_str(), "X-Api", "fixture"));
        assert!(!send(2, url.as_str(), "X-Api", "fixture"));
        assert!(send(2, api.as_str(), "X-Api", "fixture"));
    }
    #[test]
    fn login_warning_blocks_open_and_start_until_acknowledged_for_this_attempt() {
        let plan = |warning: serde_json::Value| {
            LoginPlan::prepare(
                options("alpha").profile,
                &serde_json::json!({
                    "loginUrl":"https://example.com/login?private=fixture",
                    "completionUrl":"https://example.com/done",
                    "loginWarning":warning
                }),
                |_| true,
            )
        };
        let mut backend = MockBackend::new([BrowserCapability::Navigation]);
        let warned = || plan(serde_json::json!("<b>Notice</b>")).unwrap();
        assert!(matches!(
            warned().open(&mut backend),
            Err(BrowserError::InvalidCommand(_))
        ));
        assert!(matches!(
            warned().start(&mut backend, |_| Ok(())),
            Err(BrowserError::InvalidCommand(_))
        ));
        let mut accepted = warned();
        let (text, origin) = accepted.pending_warning().unwrap();
        assert_eq!(text, "<b>Notice</b>");
        assert_eq!(origin.ascii_serialization(), "https://example.com");
        accepted.acknowledge_warning();
        accepted
            .start(&mut backend, |_| Ok(()))
            .unwrap()
            .cancel()
            .unwrap();
        assert!(warned().pending_warning().is_some());
        assert!(
            plan(serde_json::json!("  "))
                .unwrap()
                .pending_warning()
                .is_none()
        );
        assert!(plan(serde_json::json!(true)).is_none());
    }
    #[test]
    fn login_button_approval_is_per_attempt_and_one_shot() {
        use BrowserCapability::*;
        let mut backend = MockBackend::new([Navigation, JavaScriptEvaluation]);
        for allow in [false, true] {
            let plan = LoginPlan::prepare(options("alpha").profile, &serde_json::json!({
                "loginUrl":"https://example.com/login","loginButton":"#login","cookiesToFind":[],
                "completionUrl":"https://example.com/done"
            }), |_|true).unwrap();
            let mut attempt = plan.start(&mut backend, |_| Ok(())).unwrap();
            attempt.next_event(|_| false).unwrap();
            let result = attempt
                .activate_login_button(|url, selector| {
                    assert_eq!(url.as_str(), "https://example.com/login");
                    assert_eq!(selector, "#login");
                    allow
                })
                .unwrap();
            assert_eq!(result.is_some(), allow);
            assert!(
                attempt
                    .activate_login_button(|_, _| panic!("second approval"))
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                attempt.session().pending_javascript.len(),
                usize::from(allow)
            );
            assert!(!attempt.requirements.is_satisfied());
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
    fn plugin_profile_ids_reject_platform_path_aliases() {
        let invalid = [
            "youtube.",
            "youtube...",
            ".",
            "..",
            "../youtube",
            "youtube/child",
            r"youtube\child",
        ];
        for id in invalid {
            assert_eq!(
                PluginProfileId(id.into()).validate(),
                Err(BrowserError::InvalidPluginProfileId(id.into()))
            );
        }

        for device in ["con", "prn", "aux", "nul"]
            .into_iter()
            .map(String::from)
            .chain((1..=9).flat_map(|number| [format!("com{number}"), format!("lpt{number}")]))
        {
            for suffix in ["", ".txt", ".profile.data"] {
                let id = format!("{device}{suffix}");
                assert_eq!(
                    PluginProfileId(id.clone()).validate(),
                    Err(BrowserError::InvalidPluginProfileId(id))
                );
            }
        }

        for id in [
            "youtube",
            "youtube.v2",
            "console",
            "con-fig",
            "auxiliary",
            "nul_",
            "com10",
            "lpt0",
        ] {
            assert_eq!(PluginProfileId(id.into()).validate(), Ok(()));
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
        let evaluation = session
            .evaluate_javascript(JavaScriptRequest {
                source: "document.cookie".into(),
            })
            .unwrap();
        assert_eq!(session.next_event().unwrap(), None);

        session.complete_javascript(evaluation, Ok(JavaScriptResult::Json(json!("mock-cookie"))));
        assert_eq!(
            session.next_event().unwrap(),
            Some(BrowserEvent::JavaScriptFinished {
                evaluation,
                result: JavaScriptResult::Json(json!("mock-cookie")),
            })
        );

        let failed = session
            .evaluate_javascript(JavaScriptRequest {
                source: "throw new Error('test')".into(),
            })
            .unwrap();
        session.complete_javascript(failed, Err("test failure".into()));
        assert_eq!(
            session.next_event().unwrap(),
            Some(BrowserEvent::JavaScriptFailed {
                evaluation: failed,
                message: "test failure".into(),
            })
        );
    }

    #[test]
    fn user_agent_is_an_open_time_capability() {
        let mut backend = MockBackend::new([]);
        let mut requested = options("youtube");
        requested.user_agent = Some(UserAgent("Magpie test agent".into()));

        assert!(
            !backend
                .capabilities()
                .supports(BrowserCapability::UserAgentConfiguration)
        );
        assert!(matches!(
            backend.open(requested),
            Err(BrowserError::Unsupported(
                BrowserCapability::UserAgentConfiguration
            ))
        ));

        let mut supported = MockBackend::new([BrowserCapability::UserAgentConfiguration]);
        let mut requested = options("youtube");
        requested.user_agent = Some(UserAgent("Magpie test agent".into()));
        let session = supported.open(requested).unwrap();
        assert_eq!(
            session.user_agent,
            Some(UserAgent("Magpie test agent".into()))
        );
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

    #[test]
    fn url_filtered_cookie_queries_reject_unavailable_filtering_without_jar_fallback() {
        let url = Url::parse("https://example.com/private").unwrap();
        let mut backend = MockBackend::new([BrowserCapability::CookieAccess]);
        let mut session = backend.open(options("youtube")).unwrap();
        session.set_cookie(cookie("whole-jar")).unwrap();

        assert_eq!(
            session.cookies(CookieQuery {
                url: Some(url.clone()),
                name: None,
            }),
            Err(BrowserError::Unsupported(
                BrowserCapability::CookieUrlFiltering
            ))
        );
        assert_eq!(
            session
                .cookies(CookieQuery {
                    url: None,
                    name: None,
                })
                .unwrap(),
            vec![cookie("whole-jar")]
        );

        let mut backend = MockBackend::new([
            BrowserCapability::CookieAccess,
            BrowserCapability::CookieUrlFiltering,
        ]);
        let mut session = backend.open(options("patreon")).unwrap();
        session.set_cookie(cookie("whole-jar")).unwrap();
        session
            .url_cookie_results
            .insert(url.clone(), vec![cookie("url-scoped")]);

        assert_eq!(
            session
                .cookies(CookieQuery {
                    url: Some(url),
                    name: Some("url-scoped".into()),
                })
                .unwrap(),
            vec![cookie("url-scoped")]
        );
    }

    #[test]
    fn persistent_profiles_use_validated_plugin_children_and_exclusive_claims() {
        let root = std::env::temp_dir().join("magpie-browser-profiles");
        let mut backend = MockBackend::new([BrowserCapability::PersistentProfileStorage]);
        let persistent = |plugin_id: &str| BrowserSessionOptions {
            profile: BrowserProfile {
                plugin_id: PluginProfileId(plugin_id.into()),
                storage: ProfileStorage::Persistent {
                    root_dir: root.clone(),
                },
            },
            user_agent: None,
        };

        let mut youtube = backend.open(persistent("youtube")).unwrap();
        assert_eq!(
            youtube.profile().persistent_data_dir().unwrap(),
            Some(root.join("youtube"))
        );
        assert!(matches!(
            backend.open(persistent("youtube")),
            Err(BrowserError::PersistentProfileInUse(path)) if path == root.join("youtube")
        ));
        youtube.close().unwrap();
        backend.open(persistent("youtube")).unwrap();

        let invalid = BrowserProfile {
            plugin_id: PluginProfileId("../youtube".into()),
            storage: ProfileStorage::Persistent { root_dir: root },
        };
        assert_eq!(
            invalid.persistent_data_dir(),
            Err(BrowserError::InvalidPluginProfileId("../youtube".into()))
        );
    }

    #[test]
    fn stopped_observers_drop_queued_and_later_callbacks() {
        let mut backend = MockBackend::new([BrowserCapability::RequestObservation]);
        let mut session = backend.open(options("youtube")).unwrap();
        let observation = RequestObservationOptions {
            request_headers: HeaderCapture::All,
            response_headers: HeaderCapture::None,
        };
        let first = session
            .start_request_observation(observation.clone())
            .unwrap();
        let second = session.start_request_observation(observation).unwrap();
        assert_eq!((first, second), (ObserverId(1), ObserverId(2)));

        let event = RequestEvent::Failed {
            request: RequestId("request-1".into()),
            message: "cancelled".into(),
        };
        session.queue_request_observed(first, event.clone());
        session.stop_request_observation(first).unwrap();
        session.queue_request_observed(first, event);
        assert_eq!(session.next_event().unwrap(), None);
    }

    #[test]
    fn named_header_capture_is_ascii_case_insensitive() {
        let capture = HeaderCapture::Named(BTreeSet::from(["authorization".into()]));
        assert!(capture.matches("Authorization"));
        assert!(capture.matches("AUTHORIZATION"));
        assert!(!capture.matches("Cookie"));
    }
}
