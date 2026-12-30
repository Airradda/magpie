use super::PluginProfileId;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

/// Outstanding Grayjay requirements for one login attempt. Only feed events
/// accepted by the host's origin, cookie and header policies. Discard on close.
pub struct LoginRequirements {
    owner: PluginProfileId,
    completion: Option<(Url, bool)>,
    cookies: BTreeSet<String>,
    headers: BTreeSet<String>,
    domains: BTreeSet<(String, String)>,
}

impl LoginRequirements {
    pub(super) fn owner(&self) -> &PluginProfileId {
        &self.owner
    }
    pub(super) fn needs_cookies(&self) -> bool {
        !self.cookies.is_empty()
    }
    pub(super) fn needs_headers(&self) -> bool {
        !self.headers.is_empty() || !self.domains.is_empty()
    }
    /// Reject configurations without any observable success condition.
    pub fn new(owner: PluginProfileId, config: &serde_json::Value) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Fields {
            completion_url: Option<String>,
            cookies_to_find: Option<BTreeSet<String>>,
            headers_to_find: Option<BTreeSet<String>>,
            domain_headers_to_find: Option<BTreeMap<String, BTreeSet<String>>>,
        }
        owner.validate().ok()?;
        config.as_object()?;
        let fields = Fields::deserialize(config).ok()?;
        let completion = match fields.completion_url.as_deref() {
            None | Some("") => None,
            Some(raw) => {
                let base = raw.strip_suffix("?*");
                let url = Url::parse(base.unwrap_or(raw)).ok()?;
                if url.scheme() != "https"
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || (base.is_some() && (url.query().is_some() || url.fragment().is_some()))
                {
                    return None;
                }
                Some((url, base.is_some()))
            }
        };
        let mut headers = BTreeSet::new();
        let mut domains = BTreeSet::new();
        for name in fields.headers_to_find.unwrap_or_default() {
            headers.insert(
                wreq::header::HeaderName::from_bytes(name.as_bytes())
                    .ok()?
                    .to_string(),
            );
        }
        for (domain, names) in fields.domain_headers_to_find.unwrap_or_default() {
            for name in names {
                domains.insert((
                    domain.to_ascii_lowercase(),
                    wreq::header::HeaderName::from_bytes(name.as_bytes())
                        .ok()?
                        .to_string(),
                ));
            }
        }
        let result = Self {
            owner,
            completion,
            cookies: fields.cookies_to_find.unwrap_or_default(),
            headers,
            domains,
        };
        (!result.is_satisfied()).then_some(result)
    }

    /// Record a successful top-level navigation, never a subresource load.
    pub fn navigation(&mut self, owner: &PluginProfileId, url: &Url) {
        if owner != &self.owner {
            return;
        }
        if let Some((expected, ignore_query)) = &self.completion {
            let mut actual = url.clone();
            if *ignore_query {
                actual.set_query(None);
            }
            if actual == *expected {
                self.completion = None;
            }
        }
    }

    /// Record a cookie returned by a URL-filtered host query.
    pub fn cookie(&mut self, owner: &PluginProfileId, name: &str) {
        if owner == &self.owner {
            self.cookies.remove(name);
        }
    }

    /// Record an accepted field using its host-approved request origin.
    pub fn header(&mut self, owner: &PluginProfileId, origin: &Url, name: &str) {
        if owner != &self.owner || origin.scheme() != "https" {
            return;
        }
        let Some(host) = origin.host_str() else {
            return;
        };
        let name = name.to_ascii_lowercase();
        self.headers.remove(&name);
        self.domains.remove(&(host.to_owned(), name));
    }

    /// This reports requirement coverage only. The host still owns login success.
    pub fn is_satisfied(&self) -> bool {
        self.completion.is_none()
            && self.cookies.is_empty()
            && self.headers.is_empty()
            && self.domains.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requires_all_evidence_for_one_plugin_and_exact_hosts() {
        let id = PluginProfileId("alpha".into());
        let other = PluginProfileId("beta".into());
        let url = Url::parse("https://example.test/done?state=test").unwrap();
        let mut pending = LoginRequirements::new(
            id.clone(),
            &json!({
                "completionUrl":"https://example.test/done?*","cookiesToFind":["SID"],
                "headersToFind":["Authorization"],"domainHeadersToFind":{"EXAMPLE.test":["X-App"]}
            }),
        )
        .unwrap();
        pending.navigation(&id, &url);
        pending.cookie(&id, "sid");
        pending.header(&id, &url, "authorization");
        pending.header(
            &id,
            &Url::parse("https://sub.example.test").unwrap(),
            "x-app",
        );
        pending.header(&other, &url, "x-app");
        assert!(!pending.is_satisfied());
        pending.cookie(&id, "SID");
        assert!(!pending.is_satisfied());
        pending.header(&id, &url, "x-app");
        assert!(pending.is_satisfied());
    }

    #[test]
    fn exact_completion_preserves_query_and_rejects_other_profiles() {
        let id = PluginProfileId("alpha".into());
        let url = Url::parse("https://example.test/done").unwrap();
        let mut pending =
            LoginRequirements::new(id.clone(), &json!({"completionUrl":url})).unwrap();
        pending.navigation(&id, &url.join("?unexpected").unwrap());
        pending.navigation(&PluginProfileId("beta".into()), &url);
        assert!(!pending.is_satisfied());
        pending.navigation(&id, &url);
        assert!(pending.is_satisfied());
    }

    #[test]
    fn no_automatic_success_from_empty_or_invalid_conditions() {
        for config in [
            json!({}),
            json!({"completionUrl":"?*"}),
            json!({"headersToFind":["bad name"]}),
            json!({"cookiesToFind":null}),
        ] {
            assert!(LoginRequirements::new(PluginProfileId("alpha".into()), &config).is_none());
        }
    }
}
