//! Origin and relying-party ID checks (WebAuthn §5.1.3 steps 7–8, §5.1.4 step 8).
//!
//! These are the checks that stop one site from using another site's passkeys, so the
//! origin always comes from the browser (the page's URL), never from the page's script.

use super::WebAuthnError;

/// A secure-context origin a ceremony runs for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageOrigin {
    /// Serialized origin, e.g. `https://example.com` or `http://localhost:3000`.
    pub origin: String,
    /// The origin's effective domain (its host), lowercase.
    pub host: String,
}

impl PageOrigin {
    pub fn from_url(url: &str) -> Result<Self, WebAuthnError> {
        let url = url::Url::parse(url)
            .map_err(|_| WebAuthnError::security("The page URL is not valid."))?;
        let host = match url.host() {
            Some(url::Host::Domain(d)) => d.to_ascii_lowercase(),
            Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => {
                return Err(WebAuthnError::security(
                    "Passkeys are not available on IP-address origins.",
                ));
            }
            None => return Err(WebAuthnError::security("This page has no host.")),
        };
        let secure = match url.scheme() {
            "https" => true,
            "http" => is_localhost(&host),
            _ => false,
        };
        if !secure {
            return Err(WebAuthnError::security(
                "Passkeys need a secure (https) page.",
            ));
        }
        Ok(Self {
            origin: url.origin().ascii_serialization(),
            host,
        })
    }

    /// Resolves the RP ID a page asked for (or the default) against this origin.
    pub fn rp_id(&self, requested: Option<&str>) -> Result<String, WebAuthnError> {
        let Some(requested) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(self.host.clone());
        };
        let rp_id = requested.trim_end_matches('.').to_ascii_lowercase();
        if rp_id == self.host {
            return Ok(rp_id);
        }
        let is_suffix = self.host.ends_with(&format!(".{rp_id}"));
        // A registrable suffix must not itself be a public suffix such as `com` or
        // `github.io`, or every site under it could share credentials.
        let is_public_suffix =
            psl::suffix_str(&rp_id) == Some(rp_id.as_str()) || psl::domain_str(&rp_id).is_none();
        if is_suffix && !is_public_suffix {
            Ok(rp_id)
        } else {
            Err(WebAuthnError::security(format!(
                "The RP ID \"{requested}\" is not valid for {}.",
                self.origin
            )))
        }
    }
}

fn is_localhost(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost")
}

/// Whether two URLs share a scheme, host and port.
pub fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => {
            let (a, b) = (a.origin(), b.origin());
            a.is_tuple() && a == b
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(url: &str) -> PageOrigin {
        PageOrigin::from_url(url).unwrap()
    }

    #[test]
    fn secure_contexts_only() {
        assert!(PageOrigin::from_url("http://example.com").is_err());
        assert!(PageOrigin::from_url("https://1.2.3.4").is_err());
        assert!(PageOrigin::from_url("file:///tmp/a.html").is_err());
        assert_eq!(
            origin("http://localhost:8080/x").origin,
            "http://localhost:8080"
        );
        assert_eq!(
            origin("https://Login.Example.com/a?b").host,
            "login.example.com"
        );
    }

    #[test]
    fn rp_id_must_be_a_registrable_suffix() {
        let o = origin("https://login.example.com");
        assert_eq!(o.rp_id(None).unwrap(), "login.example.com");
        assert_eq!(o.rp_id(Some("example.com")).unwrap(), "example.com");
        assert_eq!(o.rp_id(Some("EXAMPLE.com")).unwrap(), "example.com");
        assert!(o.rp_id(Some("com")).is_err());
        assert!(o.rp_id(Some("other.com")).is_err());
        assert!(o.rp_id(Some("ample.com")).is_err());
        assert!(o.rp_id(Some("evil-example.com")).is_err());

        let gh = origin("https://alice.github.io");
        assert!(gh.rp_id(Some("github.io")).is_err());
        assert_eq!(
            gh.rp_id(Some("alice.github.io")).unwrap(),
            "alice.github.io"
        );

        assert_eq!(
            origin("http://localhost:3000")
                .rp_id(Some("localhost"))
                .unwrap(),
            "localhost"
        );
    }

    #[test]
    fn same_origin_compares_tuples() {
        assert!(same_origin("https://a.com/x", "https://a.com/y?z"));
        assert!(!same_origin("https://a.com", "https://b.a.com"));
        assert!(!same_origin("https://a.com", "http://a.com"));
        assert!(!same_origin("about:blank", "about:blank"));
    }
}
