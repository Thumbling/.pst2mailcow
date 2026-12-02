//! CalDAV/CardDAV target for SOGo. Direct collection URLs, Basic Auth,
//! deterministic resource names, no PROPFIND discovery.

use base64::Engine as _;
use p2m_core::domain::DavResult;
use p2m_core::engine::DavSink;
use p2m_core::error::{Error, ErrorCode, Result};

pub struct DavTarget {
    agent: ureq::Agent,
    auth: String,
    user: String,
    allow_loopback_http: bool,
}

impl DavTarget {
    pub fn new(user: &str, password: &str) -> Self {
        Self::new_inner(user, password, false)
    }

    /// Test-only constructor for local mock servers. It permits plain HTTP
    /// only for loopback hosts; production uses [`DavTarget::new`].
    #[cfg(feature = "test-loopback-dav")]
    #[doc(hidden)]
    pub fn new_for_local_http(user: &str, password: &str) -> Self {
        Self::new_inner(user, password, true)
    }

    fn new_inner(user: &str, password: &str, allow_loopback_http: bool) -> Self {
        let auth = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
        );
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(20))
            .timeout_write(std::time::Duration::from_secs(120))
            .timeout_read(std::time::Duration::from_secs(120))
            .build();
        Self {
            agent,
            auth,
            user: user.to_string(),
            allow_loopback_http,
        }
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    fn resource_url(collection: &str, name: &str) -> String {
        let base = collection.trim_end_matches('/');
        format!("{base}/{}", urlencoding::encode(name))
    }
}

fn is_loopback_http(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "::1"))
}

impl DavSink for DavTarget {
    fn ensure_collection(&mut self, collection_url: &str) -> Result<()> {
        let loopback_http = self.allow_loopback_http && is_loopback_http(collection_url);
        if !collection_url.starts_with("https://") && !loopback_http {
            return Err(Error::new(
                ErrorCode::TargetInvalid,
                "DAV-Collection muss HTTPS verwenden",
            ));
        }
        // SOGo creates the personal calendar and address book on first login;
        // a PROPFIND would add a round trip and a failure mode for no benefit.
        Ok(())
    }

    fn put(
        &mut self,
        collection_url: &str,
        resource_name: &str,
        body: &[u8],
        content_type: &str,
    ) -> Result<DavResult> {
        let url = Self::resource_url(collection_url, resource_name);

        // Insert-only migration: an existing deterministic resource is the
        // result of an earlier attempt, not a reason to overwrite user data.
        match self.agent.get(&url).set("Authorization", &self.auth).call() {
            Ok(resp) => {
                let etag = resp.header("etag").map(ToOwned::to_owned);
                let _ = resp.into_string();
                return Ok(DavResult {
                    status: 200,
                    etag,
                    href: url,
                });
            }
            Err(ureq::Error::Status(404, _)) => {}
            Err(ureq::Error::Status(401, _)) => {
                return Err(Error::new(
                    ErrorCode::DavAuth,
                    "DAV-Authentifizierung fehlgeschlagen",
                ));
            }
            Err(ureq::Error::Status(403, _)) => {
                return Err(Error::new(
                    ErrorCode::DavForbidden,
                    "DAV-Zugriff verweigert",
                ));
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(Error::new(
                    ErrorCode::DavDiscovery,
                    format!("DAV-GET vor PUT: HTTP {code}"),
                ));
            }
            Err(e) => {
                return Err(Error::new(
                    ErrorCode::DavDiscovery,
                    format!("DAV nicht erreichbar: {e}"),
                ));
            }
        }

        let response = self
            .agent
            .put(&url)
            .set("Authorization", &self.auth)
            .set("Content-Type", content_type)
            .set("If-None-Match", "*")
            .send_bytes(body);

        match response {
            Ok(resp) => {
                let status = resp.status();
                let etag = resp.header("etag").map(ToOwned::to_owned);
                let _ = resp.into_string();
                Ok(DavResult {
                    status,
                    etag,
                    href: url,
                })
            }
            Err(ureq::Error::Status(401, _)) => Err(Error::new(
                ErrorCode::DavAuth,
                "DAV-Authentifizierung fehlgeschlagen",
            )),
            Err(ureq::Error::Status(403, _)) => Err(Error::new(
                ErrorCode::DavForbidden,
                format!("DAV-PUT verweigert: {resource_name}"),
            )),
            Err(ureq::Error::Status(409, _)) => Err(Error::new(
                ErrorCode::DavUidConflict,
                format!("UID-Konflikt bei {resource_name} (DAV-704)"),
            )),
            Err(ureq::Error::Status(412, _)) => Err(Error::new(
                ErrorCode::DavEtagMismatch,
                format!("ETag-Konflikt bei {resource_name} (DAV-705)"),
            )),
            Err(ureq::Error::Status(413, _)) => Err(Error::new(
                ErrorCode::DavTooLarge,
                format!("Ressource zu groß: {resource_name}"),
            )),
            Err(ureq::Error::Status(code, _)) => Err(Error::new(
                ErrorCode::DavDiscovery,
                format!("DAV-PUT HTTP {code} bei {resource_name}"),
            )),
            Err(e) => Err(Error::new(
                ErrorCode::DavDiscovery,
                format!("DAV-PUT fehlgeschlagen: {e}"),
            )),
        }
    }
}

/// Percent-encode one path segment without touching `/` in collection URLs.
pub fn encode_segment(value: &str) -> String {
    urlencoding::encode(value).into_owned()
}
