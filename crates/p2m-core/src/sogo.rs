//! Derive the SOGo personal calendar and address-book URLs from a base URL
//! and user.
//!
//! SOGo exposes them below `/SOGo/dav/<user>/Calendar/personal/` and
//! `/SOGo/dav/<user>/Contacts/personal/`. Users often paste either the web
//! root, the SOGo entry point, or an already complete DAV URL; all three must
//! produce the same two collections without duplicating `/SOGo`.

use url::Url;

use crate::error::{Error, ErrorCode, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SogoUrls {
    pub calendar: String,
    pub contacts: String,
}

/// Build both personal collection URLs for `user`.
///
/// A missing scheme is treated as HTTPS. A path prefix (for example `/mail`)
/// is preserved, while an existing `/SOGo` entry point is removed before the
/// canonical `/SOGo/dav/...` path is appended.
pub fn personal_collection_urls(base_url: &str, user: &str) -> Result<SogoUrls> {
    let base = normalize_base(base_url)?;
    let user = user.trim();
    if user.is_empty() {
        return Err(Error::new(ErrorCode::ConfigInvalid, "SOGo-Benutzer fehlt"));
    }
    if user
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#'))
    {
        return Err(Error::new(
            ErrorCode::ConfigInvalid,
            "SOGo-Benutzer enthält ungültige Zeichen",
        ));
    }

    Ok(SogoUrls {
        calendar: collection(&base, user, "Calendar")?,
        contacts: collection(&base, user, "Contacts")?,
    })
}

fn normalize_base(raw: &str) -> Result<Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(Error::new(ErrorCode::ConfigInvalid, "SOGo-Basis fehlt"));
    }
    let candidate = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let mut url = Url::parse(&candidate).map_err(|e| {
        Error::new(
            ErrorCode::ConfigInvalid,
            format!("SOGo-Basis ist keine gültige URL: {e}"),
        )
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::new(
            ErrorCode::ConfigInvalid,
            "SOGo-Basis muss http:// oder https:// verwenden",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::new(
            ErrorCode::ConfigInvalid,
            "SOGo-Basis darf keine Zugangsdaten enthalten",
        ));
    }
    url.set_query(None);
    url.set_fragment(None);

    let prefix = service_prefix(url.path()).trim_end_matches('/').to_string();
    url.set_path(if prefix.is_empty() { "/" } else { &prefix });
    Ok(url)
}

/// Remove an existing `/SOGo` entry point (and everything after it) while
/// preserving a reverse-proxy prefix such as `/mail`.
fn service_prefix(path: &str) -> &str {
    let lower = path.to_ascii_lowercase();
    let marker = "/sogo";
    let mut start = 0;
    while let Some(relative) = lower[start..].find(marker) {
        let index = start + relative;
        let after = index + marker.len();
        if after == lower.len() || lower.as_bytes()[after] == b'/' {
            return &path[..index];
        }
        start = after;
    }
    path
}

fn collection(base: &Url, user: &str, name: &str) -> Result<String> {
    let mut url = base.clone();
    {
        let mut segments = url.path_segments_mut().map_err(|_| {
            Error::new(
                ErrorCode::ConfigInvalid,
                "SOGo-Basis muss eine HTTP(S)-URL sein",
            )
        })?;
        segments.push("SOGo");
        segments.push("dav");
        segments.push(user);
        segments.push(name);
        segments.push("personal");
    }
    Ok(format!("{}/", url.as_str().trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAL: &str = "https://mail.example.de/SOGo/dav/benutzer@example.de/Calendar/personal/";
    const CONTACTS: &str =
        "https://mail.example.de/SOGo/dav/benutzer@example.de/Contacts/personal/";

    #[test]
    fn generates_both_personal_collections() {
        let urls = personal_collection_urls("https://mail.example.de", "benutzer@example.de")
            .expect("URLs erzeugen");
        assert_eq!(urls.calendar, CAL);
        assert_eq!(urls.contacts, CONTACTS);
    }

    #[test]
    fn accepts_trailing_slash_and_existing_sogo_entry_point() {
        for base in [
            "https://mail.example.de/",
            "https://mail.example.de/SOGo",
            "https://mail.example.de/SOGo/",
            "https://mail.example.de/SOGo/dav",
            "https://mail.example.de/SOGo/dav/",
            "https://mail.example.de/SOGo/dav/benutzer@example.de/Calendar/personal/",
        ] {
            let urls = personal_collection_urls(base, "benutzer@example.de")
                .unwrap_or_else(|e| panic!("{base}: {e}"));
            assert_eq!(urls.calendar, CAL, "base {base}");
            assert_eq!(urls.contacts, CONTACTS, "base {base}");
        }
    }

    #[test]
    fn preserves_reverse_proxy_prefix_and_defaults_to_https() {
        for base in [
            "mail.example.de/mail",
            "mail.example.de/mail/",
            "https://mail.example.de/mail/SOGo/",
        ] {
            let urls = personal_collection_urls(base, "benutzer@example.de")
                .unwrap_or_else(|e| panic!("{base}: {e}"));
            assert_eq!(
                urls.calendar,
                "https://mail.example.de/mail/SOGo/dav/benutzer@example.de/Calendar/personal/",
                "base {base}"
            );
            assert_eq!(
                urls.contacts,
                "https://mail.example.de/mail/SOGo/dav/benutzer@example.de/Contacts/personal/",
                "base {base}"
            );
        }
    }

    #[test]
    fn keeps_at_sign_in_the_user_segment() {
        let urls = personal_collection_urls("https://mail.example.de", "a+b@example.de")
            .expect("URLs erzeugen");
        assert!(
            urls.calendar.contains("/a+b@example.de/"),
            "{}",
            urls.calendar
        );
    }

    #[test]
    fn rejects_missing_or_unsafe_input() {
        assert_eq!(
            personal_collection_urls("", "benutzer@example.de")
                .unwrap_err()
                .code,
            ErrorCode::ConfigInvalid
        );
        assert_eq!(
            personal_collection_urls("https://mail.example.de", " ")
                .unwrap_err()
                .code,
            ErrorCode::ConfigInvalid
        );
        assert!(
            personal_collection_urls("https://mail.example.de", "a/b")
                .unwrap_err()
                .message
                .contains("ungültige Zeichen")
        );
        assert!(
            personal_collection_urls("ftp://mail.example.de", "benutzer@example.de")
                .unwrap_err()
                .message
                .contains("http")
        );
        assert!(
            personal_collection_urls("https://user:secret@mail.example.de", "benutzer@example.de")
                .unwrap_err()
                .message
                .contains("Zugangsdaten")
        );
    }
}
