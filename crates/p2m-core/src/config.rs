//! Configuration and portable data paths.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, ErrorCode, Result};

/// All local state lives in one folder, portable next to the executable
/// when that folder is writable.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub journal: PathBuf,
    pub logs: PathBuf,
    pub reports: PathBuf,
    pub tmp: PathBuf,
}

impl AppPaths {
    pub fn resolve(exe_dir: Option<&Path>) -> Result<Self> {
        let mut candidates = Vec::new();
        if let Some(dir) = exe_dir {
            candidates.push(dir.join("pst2mailcow-data"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local).join("pst2mailcow"));
        }
        candidates.push(std::env::temp_dir().join("pst2mailcow"));

        let mut last_err = None;
        for data_dir in candidates {
            match std::fs::create_dir_all(&data_dir) {
                Ok(()) => {
                    let probe = data_dir.join(".write-test");
                    match std::fs::write(&probe, b"ok") {
                        Ok(()) => {
                            let _ = std::fs::remove_file(&probe);
                            let logs = data_dir.join("logs");
                            let reports = data_dir.join("reports");
                            let tmp = data_dir.join("tmp");
                            for dir in [&logs, &reports, &tmp] {
                                std::fs::create_dir_all(dir).map_err(|e| {
                                    Error::new(ErrorCode::IoDataFolder, e.to_string())
                                })?;
                            }
                            return Ok(Self {
                                journal: data_dir.join("journal.sqlite3"),
                                data_dir,
                                logs,
                                reports,
                                tmp,
                            });
                        }
                        Err(e) => last_err = Some(e),
                    }
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(Error::new(
            ErrorCode::IoDataFolder,
            format!(
                "Kein beschreibbarer Datenordner gefunden: {}",
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "unbekannt".into())
            ),
        ))
    }
}

/// CLI/GUI configuration for a run, persisted as JSON by the CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfig {
    pub source: PathBuf,
    #[serde(default)]
    pub imap: Option<crate::domain::ImapConfig>,
    #[serde(default)]
    pub dav: Option<crate::domain::DavConfig>,
    /// Folder paths to include. Empty means all supported non-system folders.
    #[serde(default)]
    pub include: Vec<String>,
    /// Folder paths to exclude explicitly.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Skip confirmation is only honoured by the CLI's `--yes`.
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default = "default_verify_percent")]
    pub verify_percent: u8,
}

fn default_verify_percent() -> u8 {
    5
}

impl RunConfig {
    /// Stable fingerprint of the destination account. A changed target must
    /// never resume a journal whose completed items were written elsewhere.
    pub fn target_key(&self) -> String {
        let imap = self
            .imap
            .as_ref()
            .map(|c| format!("{}:{}:{}", c.host, c.port, c.user))
            .unwrap_or_default();
        let dav = self
            .dav
            .as_ref()
            .map(|c| format!("{}|{}|{}", c.user, c.calendar_url, c.contacts_url))
            .unwrap_or_default();
        format!("imap={imap}\ndav={dav}")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::new(ErrorCode::ConfigInvalid, e.to_string()))?;
        let mut config: Self = serde_json::from_str(&text)
            .map_err(|e| Error::new(ErrorCode::ConfigInvalid, e.to_string()))?;
        if let Some(dav) = config.dav.as_mut() {
            ensure_sogo_urls(dav)?;
        }
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorCode::ConfigInvalid, e.to_string()))?;
        std::fs::write(path, text).map_err(|e| Error::new(ErrorCode::ConfigInvalid, e.to_string()))
    }
}

/// Fill omitted collection URLs from `dav.base_url` and `dav.user`.
/// Explicit URLs always win, including custom SOGo collections.
fn ensure_sogo_urls(dav: &mut crate::domain::DavConfig) -> Result<()> {
    if !dav.calendar_url.trim().is_empty() && !dav.contacts_url.trim().is_empty() {
        return Ok(());
    }
    if dav.base_url.trim().is_empty() {
        return Err(Error::new(
            ErrorCode::ConfigInvalid,
            "dav.base_url fehlt; SOGo-URLs können nicht erzeugt werden",
        ));
    }
    if dav.user.trim().is_empty() {
        return Err(Error::new(
            ErrorCode::ConfigInvalid,
            "dav.user fehlt; SOGo-URLs können nicht erzeugt werden",
        ));
    }

    let urls = crate::sogo::personal_collection_urls(&dav.base_url, &dav.user)?;
    if dav.calendar_url.trim().is_empty() {
        dav.calendar_url = urls.calendar;
    }
    if dav.contacts_url.trim().is_empty() {
        dav.contacts_url = urls.contacts;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_config(contents: serde_json::Value) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        std::fs::write(&path, contents.to_string()).expect("write config");
        (dir, path)
    }

    #[test]
    fn load_generates_missing_sogo_urls() {
        let (_dir, path) = write_config(serde_json::json!({
            "source": "C:\\Mail\\archiv.pst",
            "dav": {
                "base_url": "https://mail.example.de/SOGo",
                "user": "benutzer@example.de",
                "password": "APP-PASSWORT"
            }
        }));

        let config = RunConfig::load(&path).expect("config laden");
        let dav = config.dav.expect("DAV");
        assert_eq!(
            dav.calendar_url,
            "https://mail.example.de/SOGo/dav/benutzer@example.de/Calendar/personal/"
        );
        assert_eq!(
            dav.contacts_url,
            "https://mail.example.de/SOGo/dav/benutzer@example.de/Contacts/personal/"
        );
    }

    #[test]
    fn load_keeps_explicit_sogo_urls() {
        let (_dir, path) = write_config(serde_json::json!({
            "source": "C:\\Mail\\archiv.pst",
            "dav": {
                "base_url": "https://mail.example.de",
                "calendar_url": "https://mail.example.de/custom/calendar/",
                "contacts_url": "https://mail.example.de/custom/contacts/",
                "user": "benutzer@example.de",
                "password": "APP-PASSWORT"
            }
        }));

        let config = RunConfig::load(&path).expect("config laden");
        let dav = config.dav.expect("DAV");
        assert_eq!(dav.calendar_url, "https://mail.example.de/custom/calendar/");
        assert_eq!(dav.contacts_url, "https://mail.example.de/custom/contacts/");
    }

    #[test]
    fn load_rejects_missing_dav_identity() {
        let (_dir, path) = write_config(serde_json::json!({
            "source": "C:\\Mail\\archiv.pst",
            "dav": {
                "base_url": "https://mail.example.de",
                "password": "APP-PASSWORT"
            }
        }));
        let error = RunConfig::load(&path).expect_err("user fehlt");
        assert_eq!(error.code, ErrorCode::ConfigInvalid);
        assert!(error.message.contains("dav.user"));
    }
}
