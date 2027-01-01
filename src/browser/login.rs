use super::{
    BrowserProfile, BrowserSessionOptions, LoginRequirements, NavigationRequest, UserAgent,
};
use serde::Deserialize;
use url::Url;

/// Prepared inputs for a single attempt. Construction does not open a window.
pub struct LoginPlan {
    button: Option<String>,
    warning: Option<String>,
    options: BrowserSessionOptions,
    navigation: NavigationRequest,
    requirements: LoginRequirements,
}

impl LoginPlan {
    /// Untrusted provider text. Display as plain text alongside the actual
    /// destination origin, separately from host-authored security notices.
    pub fn pending_warning(&self) -> Option<(&str, url::Origin)> {
        self.warning
            .as_deref()
            .map(|text| (text, self.navigation.url.origin()))
    }

    /// Call only after the user accepts the warning for this attempt.
    pub fn acknowledge_warning(&mut self) {
        self.warning = None;
    }

    /// The override to install before the native WebView begins loading.
    pub fn user_agent(&self) -> Option<&str> {
        self.options
            .user_agent
            .as_ref()
            .map(|agent| agent.0.as_str())
    }
    /// The host must approve the complete parsed URL independently of plugin
    /// configuration. Approval covers only the initial navigation.
    pub fn prepare(
        profile: BrowserProfile,
        authentication: &serde_json::Value,
        approve: impl FnOnce(&Url) -> bool,
    ) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Settings {
            login_button: Option<String>,
            login_url: Url,
            login_warning: Option<String>,
            user_agent: Option<String>,
        }
        let settings = Settings::deserialize(authentication).ok()?;
        let url = settings.login_url;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let user_agent = match settings.user_agent {
            Some(value) if !value.trim().is_empty() => {
                wreq::header::HeaderValue::from_str(&value).ok()?;
                Some(UserAgent(value))
            }
            _ => None,
        };
        let requirements = LoginRequirements::new(profile.plugin_id.clone(), authentication)?;
        if !approve(&url) {
            return None;
        }
        Some(Self {
            button: settings.login_button.filter(|s| !s.trim().is_empty()),
            warning: settings
                .login_warning
                .filter(|text| !text.trim().is_empty()),
            options: BrowserSessionOptions {
                profile,
                user_agent,
            },
            navigation: NavigationRequest { url },
            requirements,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::{PluginProfileId, ProfileStorage};
    use serde_json::json;

    fn profile() -> BrowserProfile {
        BrowserProfile {
            plugin_id: PluginProfileId("fixture".into()),
            storage: ProfileStorage::Ephemeral,
        }
    }

    #[test]
    fn prepares_the_approved_navigation_and_session_together() {
        let config = json!({"loginUrl":"https://example.test/login?a=1","userAgent":"Fixture/1","cookiesToFind":["SID"]});
        assert!(LoginPlan::prepare(profile(), &config, |_| false).is_none());
        let plan = LoginPlan::prepare(profile(), &config, |url| {
            url.as_str() == "https://example.test/login?a=1"
        })
        .unwrap();
        assert_eq!(plan.options.profile, profile());
        assert_eq!(plan.options.user_agent, Some(UserAgent("Fixture/1".into())));
        assert_eq!(plan.navigation.url.query(), Some("a=1"));
        assert!(!plan.requirements.is_satisfied());
    }

    #[test]
    fn rejects_invalid_inputs_before_approval() {
        for config in [
            json!({"loginUrl":"http://example.test","cookiesToFind":["SID"]}),
            json!({"loginUrl":"https://u@example.test","cookiesToFind":["SID"]}),
            json!({"loginUrl":"https://example.test","cookiesToFind":["SID"],"userAgent":"bad\r\nfield: x"}),
            json!({"loginUrl":"https://example.test"}),
        ] {
            assert!(
                LoginPlan::prepare(profile(), &config, |_| panic!(
                    "unexpected approval request"
                ))
                .is_none()
            );
        }
    }
}

impl LoginPlan {
    /// Open without navigating so the caller can install observers first.
    pub fn open<F: super::BrowserSessionFactory>(
        self,
        factory: &mut F,
    ) -> super::BrowserResult<(F::Session, NavigationRequest, LoginRequirements)> {
        use super::{BrowserCapability::*, BrowserError, BrowserSession, ProfileStorage};
        if self.warning.is_some() {
            return Err(BrowserError::InvalidCommand(
                "login warning requires acknowledgment".into(),
            ));
        }
        if self.requirements.owner() != &self.options.profile.plugin_id {
            return Err(BrowserError::InvalidCommand(
                "login profile mismatch".into(),
            ));
        }
        let mut required = vec![Navigation];
        if self.options.user_agent.is_some() {
            required.push(UserAgentConfiguration);
        }
        if matches!(
            self.options.profile.storage,
            ProfileStorage::Persistent { .. }
        ) {
            required.push(PersistentProfileStorage);
        }
        if self.requirements.needs_cookies() {
            required.extend([CookieAccess, CookieUrlFiltering]);
        }
        if self.requirements.needs_headers() {
            required.push(RequestObservation);
        }
        let check = |caps: super::BrowserCapabilities| {
            required
                .iter()
                .copied()
                .find(|cap| !caps.supports(*cap))
                .map_or(Ok(()), |cap| Err(BrowserError::Unsupported(cap)))
        };
        check(factory.capabilities())?;
        let profile = self.options.profile.clone();
        let mut session = factory.open(self.options)?;
        let result = if session.profile() != &profile {
            Err(BrowserError::Backend("unexpected login profile".into()))
        } else {
            check(session.capabilities())
        };
        if let Err(error) = result {
            session.close()?;
            return Err(error);
        }
        Ok((session, self.navigation, self.requirements))
    }
}

/// Owns the session and any host-installed observation guard for one attempt.
pub struct LoginAttempt<S: super::BrowserSession, G> {
    button: Option<(Url, String)>,
    guard: Option<G>,
    session: S,
    pub navigation: super::NavigationId,
    pending: Option<super::NavigationId>,
    header_sources: Vec<(super::ObserverId, super::RequestHeaderScope)>,
    pub requirements: LoginRequirements,
}

impl<S: super::BrowserSession, G> LoginAttempt<S, G> {
    /// Call after page load. The host must approve the specific selector
    /// and destination. Dispatch at most once, even if the element is absent.
    pub fn activate_login_button(
        &mut self,
        approve: impl FnOnce(&Url, &str) -> bool,
    ) -> super::BrowserResult<Option<super::JavaScriptEvaluationId>> {
        let Some((url, selector)) = self.button.take() else {
            return Ok(None);
        };
        if !approve(&url, &selector) {
            return Ok(None);
        }
        self.session
            .evaluate_javascript(login_click(&url, &selector))
            .map(Some)
    }

    /// Select the host-installed observer whose events may satisfy header
    /// requirements. Passing None stops accepting further header evidence.
    pub fn set_header_source(
        &mut self,
        source: Option<(super::ObserverId, super::RequestHeaderScope)>,
    ) {
        self.set_header_sources(source);
    }

    /// Replace all approved observer and origin pairs. Each request must
    /// match both parts of the same pair before a field can count.
    pub fn set_header_sources(
        &mut self,
        sources: impl IntoIterator<Item = (super::ObserverId, super::RequestHeaderScope)>,
    ) {
        self.header_sources = sources.into_iter().collect();
    }

    /// Record cookie names for a host-approved HTTPS URL. Never fall back
    /// to the unfiltered cookie jar or return values to the caller.
    pub fn check_cookies(
        &mut self,
        url: &Url,
        approve: impl FnOnce(&Url) -> bool,
    ) -> super::BrowserResult<()> {
        if self.session.lifecycle() != super::BrowserLifecycle::Open {
            return Err(super::BrowserError::Closed);
        }
        if !self.requirements.needs_cookies() {
            return Ok(());
        }
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || !approve(url)
        {
            return Err(super::BrowserError::InvalidCommand(
                "login cookie URL denied".into(),
            ));
        }
        let cookies = self.session.cookies(super::CookieQuery {
            url: Some(url.clone()),
            name: None,
        })?;
        let owner = &self.session.profile().plugin_id;
        for cookie in cookies {
            self.requirements.cookie(owner, &cookie.name);
        }
        Ok(())
    }

    /// Drain events through this method to track top-level navigation.
    /// The host independently approves each final URL as login evidence.
    pub fn next_event(
        &mut self,
        approve: impl FnOnce(&Url) -> bool,
    ) -> super::BrowserResult<Option<super::BrowserEvent>> {
        use super::BrowserEvent::*;
        let event = self.session.next_event()?;
        match &event {
            Some(RequestObserved {
                observer,
                event: super::RequestEvent::Started(request),
            }) if self.session.lifecycle() == super::BrowserLifecycle::Open => {
                if !self.header_sources.is_empty() {
                    let owner = &self.session.profile().plugin_id;
                    for field in &request.request_headers {
                        let value = field.value.trim();
                        if value.is_empty()
                            || (field.name.eq_ignore_ascii_case("authorization")
                                && value == "undefined")
                        {
                            continue;
                        }
                        if self.header_sources.iter().any(|(expected, scope)| {
                            observer == expected && scope.allows(owner, &request.url, &field.name)
                        }) {
                            self.requirements.header(owner, &request.url, &field.name);
                        }
                    }
                }
            }
            Some(NavigationStarted { navigation, .. }) => self.pending = Some(*navigation),
            Some(NavigationFinished { navigation, url }) if self.pending == Some(*navigation) => {
                self.pending = None;
                if self.session.lifecycle() == super::BrowserLifecycle::Open && approve(url) {
                    self.requirements
                        .navigation(&self.session.profile().plugin_id, url);
                }
            }
            Some(NavigationFailed { navigation, .. }) if self.pending == Some(*navigation) => {
                self.pending = None;
            }
            Some(Closed) => {
                self.header_sources.clear();
                self.pending = None;
                self.guard.take();
            }
            _ => {}
        }
        Ok(event)
    }

    pub fn session(&mut self) -> &mut S {
        &mut self.session
    }

    /// Disconnect host observers before closing the browser.
    pub fn cancel(mut self) -> super::BrowserResult<()> {
        self.guard.take();
        self.session.close()
    }
}

impl<S: super::BrowserSession, G> Drop for LoginAttempt<S, G> {
    fn drop(&mut self) {
        self.guard.take();
        if self.session.lifecycle() == super::BrowserLifecycle::Open {
            let _ = self.session.close();
        }
    }
}

impl LoginPlan {
    /// Install the host's scoped observers before the first request.
    pub fn start<F: super::BrowserSessionFactory, G>(
        self,
        factory: &mut F,
        setup: impl FnOnce(&mut F::Session) -> super::BrowserResult<G>,
    ) -> super::BrowserResult<LoginAttempt<F::Session, G>> {
        use super::BrowserSession;
        let button = self
            .button
            .as_ref()
            .map(|s| (self.navigation.url.clone(), s.clone()));
        let (mut session, request, requirements) = self.open(factory)?;
        let guard = match setup(&mut session) {
            Ok(guard) => guard,
            Err(error) => {
                session.close()?;
                return Err(error);
            }
        };
        match session.navigate(request) {
            Ok(navigation) => Ok(LoginAttempt {
                button,
                header_sources: Vec::new(),
                pending: Some(navigation),
                guard: Some(guard),
                session,
                navigation,
                requirements,
            }),
            Err(error) => {
                drop(guard);
                session.close()?;
                Err(error)
            }
        }
    }
}

fn login_click(url: &Url, selector: &str) -> super::JavaScriptRequest {
    let url = serde_json::json!(url.as_str());
    let selector = serde_json::json!(selector);
    super::JavaScriptRequest {
        source: format!(
            r#"(() => {{
        if (location.href !== {url}) return false;
        try {{
            const button = document.querySelector({selector});
            if (!button || button.disabled || typeof button.click !== "function") return false;
            button.click();
            return true;
        }} catch {{ return false; }}
    }})()"#
        ),
    }
}

#[test]
fn login_button_is_literal_and_page_bound() {
    let runtime = rquickjs::Runtime::new().unwrap();
    let context = rquickjs::Context::full(&runtime).unwrap();
    context.with(|ctx| {
        let selector = "x'); injected=true; //\n";
        let request = login_click(&Url::parse("https://example.test/login").unwrap(), selector);
        ctx.eval::<(), _>(
            r#"var location={href:'https://other.test/'}, seen='', clicks=0, injected=false;
            var document={querySelector(s){seen=s; return {click(){clicks++}}}};"#,
        )
        .unwrap();
        assert!(!ctx.eval::<bool, _>(request.source.as_str()).unwrap());
        assert_eq!(ctx.eval::<String, _>("seen").unwrap(), "");
        ctx.eval::<(), _>("location.href='https://example.test/login';")
            .unwrap();
        assert!(ctx.eval::<bool, _>(request.source.as_str()).unwrap());
        assert_eq!(ctx.eval::<String, _>("seen").unwrap(), selector);
        assert!(ctx.eval::<bool, _>("clicks===1 && !injected").unwrap());
    });
}
