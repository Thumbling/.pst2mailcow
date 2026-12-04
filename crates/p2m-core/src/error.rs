//! Stable, versioned error codes and the crate-wide error type.

use serde::{Deserialize, Serialize};

/// Stable error code. Codes never change meaning between releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    // PST
    PstLocked,
    PstNotPst,
    PstDamaged,
    PstPassword,
    PstUnsupportedEncoding,
    PstFolderCycle,
    PstItemUnreadable,
    PstPropertyInvalid,
    // MIME
    MimeHeaderInjection,
    MimeRtfFailed,
    MimeAttachmentTooLarge,
    MimeTnefUndecodable,
    // Calendar
    CalRecurrenceInconsistent,
    CalHijriUnsupported,
    CalTimezoneUnknown,
    CalExceptionMissingOriginal,
    // Contacts
    VcfMissingFn,
    VcfPhotoTooLarge,
    VcfVlistUnsupported,
    // IMAP
    ImapAuth,
    ImapQuota,
    ImapFolder,
    ImapAppendRejected,
    ImapConnectionLost,
    ImapVerifyMismatch,
    // DAV
    DavAuth,
    DavDiscovery,
    DavForbidden,
    DavUidConflict,
    DavEtagMismatch,
    DavVerifyMismatch,
    DavTooLarge,
    // Engine
    EngJournal,
    EngPlanChanged,
    EngCancelled,
    EngUnexpectedState,
    // Local IO
    IoDataFolder,
    IoDiskFull,
    IoTempFile,
    IoLog,
    // Configuration / input
    ConfigInvalid,
    TargetInvalid,
    SourceInvalid,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        use ErrorCode::*;
        match self {
            PstLocked => "PST-101",
            PstNotPst => "PST-102",
            PstDamaged => "PST-103",
            PstPassword => "PST-104",
            PstUnsupportedEncoding => "PST-105",
            PstFolderCycle => "PST-201",
            PstItemUnreadable => "PST-202",
            PstPropertyInvalid => "PST-203",
            MimeHeaderInjection => "MIME-301",
            MimeRtfFailed => "MIME-302",
            MimeAttachmentTooLarge => "MIME-303",
            MimeTnefUndecodable => "MIME-304",
            CalRecurrenceInconsistent => "CAL-401",
            CalHijriUnsupported => "CAL-402",
            CalTimezoneUnknown => "CAL-403",
            CalExceptionMissingOriginal => "CAL-404",
            VcfMissingFn => "VCF-501",
            VcfPhotoTooLarge => "VCF-502",
            VcfVlistUnsupported => "VCF-503",
            ImapAuth => "IMAP-601",
            ImapQuota => "IMAP-602",
            ImapFolder => "IMAP-603",
            ImapAppendRejected => "IMAP-604",
            ImapConnectionLost => "IMAP-605",
            ImapVerifyMismatch => "IMAP-606",
            DavAuth => "DAV-701",
            DavDiscovery => "DAV-702",
            DavForbidden => "DAV-703",
            DavUidConflict => "DAV-704",
            DavEtagMismatch => "DAV-705",
            DavVerifyMismatch => "DAV-706",
            DavTooLarge => "DAV-707",
            EngJournal => "ENG-801",
            EngPlanChanged => "ENG-802",
            EngCancelled => "ENG-803",
            EngUnexpectedState => "ENG-804",
            IoDataFolder => "IO-901",
            IoDiskFull => "IO-902",
            IoTempFile => "IO-903",
            IoLog => "IO-904",
            ConfigInvalid => "CFG-001",
            TargetInvalid => "TGT-001",
            SourceInvalid => "SRC-001",
        }
    }

    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            ErrorCode::ImapConnectionLost
                | ErrorCode::DavDiscovery
                | ErrorCode::DavEtagMismatch
                | ErrorCode::IoDiskFull
        )
    }

    pub fn is_stop(self) -> bool {
        matches!(
            self,
            ErrorCode::ImapAuth
                | ErrorCode::ImapQuota
                | ErrorCode::DavAuth
                | ErrorCode::DavForbidden
                | ErrorCode::PstLocked
                | ErrorCode::PstDamaged
                | ErrorCode::PstPassword
                | ErrorCode::IoDataFolder
        )
    }
}

/// Human-readable, stably coded error.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{code}: {message}", code = self.code.as_str())]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
    pub detail: Option<String>,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<rusqlite::Error> for Error {
    fn from(value: rusqlite::Error) -> Self {
        Error::new(ErrorCode::EngJournal, value.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        let code = match value.kind() {
            std::io::ErrorKind::WriteZero | std::io::ErrorKind::StorageFull => {
                ErrorCode::IoDiskFull
            }
            _ => ErrorCode::IoDataFolder,
        };
        Error::new(code, value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_item_failures_do_not_stop_the_run() {
        assert!(!ErrorCode::PstItemUnreadable.is_stop());
        assert!(ErrorCode::PstDamaged.is_stop());
    }
}
