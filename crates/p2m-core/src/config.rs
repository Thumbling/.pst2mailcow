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
        serde_json::from_str(&text).map_err(|e| Error::new(ErrorCode::ConfigInvalid, e.to_string()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorCode::ConfigInvalid, e.to_string()))?;
        std::fs::write(path, text).map_err(|e| Error::new(ErrorCode::ConfigInvalid, e.to_string()))
    }
}
