use super::{HeaderCapture, PluginProfileId};
use std::collections::{BTreeMap, BTreeSet};
use url::{Origin, Url};

/// A host-approved origin for one plugin. The caller must supply the session's
/// actual owner and request URL, including on each redirect. Never stores values.
pub struct RequestHeaderScope {
    owner: PluginProfileId,
    origin: Origin,
    names: HeaderCapture,
}

impl RequestHeaderScope {
    /// Combine global and exact-host names within one trusted origin.
    /// Build a separate scope for each approved origin. HTTP is limited to
    /// numeric loopback addresses for local fixtures.
    pub fn new(
        owner: PluginProfileId,
        approved: &Url,
        headers_to_find: &BTreeSet<String>,
        domain_headers_to_find: &BTreeMap<String, BTreeSet<String>>,
    ) -> Option<Self> {
        owner.validate().ok()?;
        let host = approved.host_str()?;
        let local = matches!(approved.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(approved.host(), Some(url::Host::Ipv6(ip)) if ip.is_loopback());
        if !(approved.scheme() == "https" || (approved.scheme() == "http" && local))
            || !approved.username().is_empty()
            || approved.password().is_some()
        {
            return None;
        }
        let mut names = headers_to_find.clone();
        for (domain, fields) in domain_headers_to_find {
            if host.eq_ignore_ascii_case(domain) {
                names.extend(fields.iter().cloned());
            }
        }
        for name in &names {
            wreq::header::HeaderName::from_bytes(name.as_bytes()).ok()?;
        }
        Some(Self {
            owner,
            origin: approved.origin(),
            names: HeaderCapture::Named(names),
        })
    }

    /// Check before copying a field value out of the native request.
    pub fn allows(&self, session: &PluginProfileId, url: &Url, name: &str) -> bool {
        session == &self.owner
            && matches!(url.scheme(), "https" | "http")
            && url.origin() == self.origin
            && url.username().is_empty()
            && url.password().is_none()
            && self.names.matches(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_global_and_domain_names_to_the_approved_session() {
        let owner = PluginProfileId("alpha".into());
        let url = Url::parse("https://example.test/start").unwrap();
        let scope = RequestHeaderScope::new(
            owner.clone(),
            &url,
            &["Authorization".into()].into(),
            &[
                ("EXAMPLE.test".into(), ["X-Local".into()].into()),
                ("other.test".into(), ["X-Other".into()].into()),
            ]
            .into(),
        )
        .unwrap();
        let next = url.join("/next").unwrap();
        assert!(scope.allows(&owner, &next, "authorization"));
        assert!(scope.allows(&owner, &next, "X-LOCAL"));
        assert!(!scope.allows(&owner, &next, "x-other"));
        assert!(!scope.allows(&PluginProfileId("beta".into()), &next, "authorization"));
        for other in [
            "http://example.test",
            "https://sub.example.test",
            "blob:https://example.test/id",
            "https://example.test:444",
            "https://example.test.invalid",
            "https://user@example.test",
        ] {
            assert!(!scope.allows(&owner, &Url::parse(other).unwrap(), "authorization"));
        }
    }

    #[test]
    fn rejects_invalid_scope_inputs() {
        for (id, url, name) in [
            ("alpha", "http://example.test", "x"),
            ("alpha", "https://example.test", "bad name"),
            ("../", "https://example.test", "x"),
            ("alpha", "file:///tmp/test", "x"),
        ] {
            assert!(
                RequestHeaderScope::new(
                    PluginProfileId(id.into()),
                    &Url::parse(url).unwrap(),
                    &[name.into()].into(),
                    &BTreeMap::new()
                )
                .is_none()
            );
        }
    }
}
