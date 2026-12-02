//! IMAP target: folder creation and APPEND with UIDPLUS when available.

use std::collections::HashSet;

use io_imap::client::{ImapClient, ImapClientStd, ImapClientStdConnectOptions};
use io_imap::types::flag::Flag;
use io_imap::types::mailbox::Mailbox;
use p2m_core::domain::AppendResult;
use p2m_core::engine::MailSink;
use p2m_core::error::{Error, ErrorCode, Result};

/// One authenticated IMAP connection. The engine uses one connection per run.
pub struct ImapTarget {
    client: ImapClientStd,
    ensured: HashSet<String>,
    user: String,
}

impl ImapTarget {
    pub fn connect(host: &str, port: u16, tls: bool, user: &str, password: &str) -> Result<Self> {
        let scheme = if tls { "imaps" } else { "imap" };
        let url = url::Url::parse(&format!("{scheme}://{host}:{port}"))
            .map_err(|e| Error::new(ErrorCode::TargetInvalid, e.to_string()))?;
        let (mut client, _capabilities) =
            ImapClientStd::connect(&url, ImapClientStdConnectOptions::default())
                .map_err(classify)?;
        client
            .login(user, password, Default::default())
            .map_err(classify)?;
        Ok(Self {
            client,
            ensured: HashSet::new(),
            user: user.to_string(),
        })
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    fn mailbox(name: &str) -> Result<Mailbox<'static>> {
        let encoded = encode_modified_utf7(name);
        Mailbox::try_from(encoded)
            .map_err(|e| Error::new(ErrorCode::ImapFolder, format!("Ungültiger Ordnername: {e}")))
    }

    fn folder_exists(&mut self, name: &str) -> bool {
        let Ok(mailbox) = Self::mailbox(name) else {
            return false;
        };
        self.client.select(mailbox, Default::default()).is_ok()
    }
}

impl MailSink for ImapTarget {
    fn ensure_folder(&mut self, folder: &str) -> Result<()> {
        if self.ensured.contains(folder) {
            return Ok(());
        }
        if self.folder_exists(folder) {
            self.ensured.insert(folder.to_string());
            return Ok(());
        }
        let mailbox = Self::mailbox(folder)?;
        match self.client.create(mailbox) {
            Ok(()) => {
                self.ensured.insert(folder.to_string());
                Ok(())
            }
            Err(e) => {
                // Race: another connection may have created it.
                if self.folder_exists(folder) {
                    self.ensured.insert(folder.to_string());
                    Ok(())
                } else {
                    Err(classify_folder(e, folder))
                }
            }
        }
    }

    fn append(
        &mut self,
        folder: &str,
        bytes: &[u8],
        flags: &[String],
        internal_date: Option<i64>,
    ) -> Result<AppendResult> {
        let mailbox = Self::mailbox(folder)?;
        let mut imap_flags = Vec::new();
        for flag in flags {
            match flag.as_str() {
                "\\Seen" => imap_flags.push(Flag::Seen),
                "\\Answered" => imap_flags.push(Flag::Answered),
                "\\Flagged" => imap_flags.push(Flag::Flagged),
                "\\Draft" => imap_flags.push(Flag::Draft),
                other if other.starts_with('\\') => {}
                other => {
                    if let Ok(atom) = io_imap::types::core::Atom::try_from(other.to_string()) {
                        imap_flags.push(Flag::Keyword(atom));
                    }
                }
            }
        }
        let date = internal_date.and_then(to_imap_datetime);
        let opts = io_imap::rfc3501::append::ImapMessageAppendOptions {
            flags: imap_flags,
            date,
            non_sync: false,
        };
        let (_exists, append_uid) = self.client.append(mailbox, bytes, opts).map_err(classify)?;
        Ok(AppendResult {
            uid_validity: append_uid.map(|(v, _)| v),
            uid: append_uid.map(|(_, u)| u),
            bytes: bytes.len() as u64,
        })
    }
}

fn to_imap_datetime(ts: i64) -> Option<io_imap::types::datetime::DateTime> {
    use chrono::{FixedOffset, TimeZone};
    let offset = FixedOffset::east_opt(0)?;
    let dt = offset.timestamp_opt(ts, 0).single()?;
    io_imap::types::datetime::DateTime::try_from(dt).ok()
}

fn classify(error: impl std::fmt::Display) -> Error {
    let text = error.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("authentic") || lower.contains("login failed") || lower.contains("auth") {
        Error::new(ErrorCode::ImapAuth, text)
    } else if lower.contains("quota") || lower.contains("over quota") {
        Error::new(ErrorCode::ImapQuota, text)
    } else if lower.contains("connection") || lower.contains("eof") || lower.contains("timed out") {
        Error::new(ErrorCode::ImapConnectionLost, text)
    } else {
        Error::new(ErrorCode::ImapAppendRejected, text)
    }
}

fn classify_folder(error: impl std::fmt::Display, folder: &str) -> Error {
    Error::new(
        ErrorCode::ImapFolder,
        format!("Ordner {folder} konnte nicht angelegt werden: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_umlauts_as_modified_utf7() {
        assert_eq!(encode_modified_utf7("Ordner ä"), "Ordner &AOQ-");
        assert_eq!(encode_modified_utf7("A&B"), "A&-B");
        assert_eq!(encode_modified_utf7("INBOX"), "INBOX");
    }
}

/// RFC 3501 modified UTF-7 mailbox encoding.
pub fn encode_modified_utf7(name: &str) -> String {
    let mut out = String::new();
    let mut pending = String::new();
    let flush = |pending: &mut String, out: &mut String| {
        if pending.is_empty() {
            return;
        }
        let mut utf16 = Vec::with_capacity(pending.len() * 2);
        for unit in pending.encode_utf16() {
            utf16.extend_from_slice(&unit.to_be_bytes());
        }
        let encoded =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD_NO_PAD, &utf16);
        out.push('&');
        out.push_str(&encoded.replace('/', ","));
        out.push('-');
        pending.clear();
    };
    for ch in name.chars() {
        if ch.is_ascii() && (0x20..=0x7e).contains(&(ch as u32)) {
            flush(&mut pending, &mut out);
            if ch == '&' {
                out.push_str("&-");
            } else {
                out.push(ch);
            }
        } else {
            pending.push(ch);
        }
    }
    flush(&mut pending, &mut out);
    out
}
