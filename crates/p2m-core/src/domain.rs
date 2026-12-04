//! Normalised domain model shared by PST, renderers, targets and the engine.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{Error, ErrorCode, Result};

/// Classification of a PST item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Mail,
    Appointment,
    Contact,
    DistributionList,
    Task,
    Note,
    Unknown,
}

impl ItemKind {
    pub fn from_message_class(class: &str) -> Self {
        let c = class.trim();
        if c.starts_with("IPM.Note")
            || c.starts_with("Report.")
            || c.starts_with("IPM.Schedule.Meeting")
        {
            Self::Mail
        } else if c.starts_with("IPM.Appointment") {
            Self::Appointment
        } else if c.starts_with("IPM.Contact") {
            Self::Contact
        } else if c.starts_with("IPM.DistList") {
            Self::DistributionList
        } else if c.starts_with("IPM.Task") {
            Self::Task
        } else if c.starts_with("IPM.StickyNote") || c.starts_with("IPM.Post") {
            Self::Note
        } else {
            Self::Unknown
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mail => "mail",
            Self::Appointment => "appointment",
            Self::Contact => "contact",
            Self::DistributionList => "distribution-list",
            Self::Task => "task",
            Self::Note => "note",
            Self::Unknown => "unknown",
        }
    }
}

/// Role of a PST folder, used for default target mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderKind {
    Inbox,
    Sent,
    Drafts,
    Deleted,
    Junk,
    Archive,
    Calendar,
    Contacts,
    Tasks,
    Notes,
    SyncIssues,
    Search,
    Other,
}

impl FolderKind {
    pub fn from_name(name: &str, has_subfolders: bool) -> Self {
        let n = name.trim().to_lowercase();
        match n.as_str() {
            "posteingang" | "inbox" => Self::Inbox,
            "gesendete elemente" | "sent items" | "sent" => Self::Sent,
            "entwürfe" | "entwurfe" | "drafts" => Self::Drafts,
            "gelöschte elemente" | "geloschte elemente" | "deleted items" | "trash" => {
                Self::Deleted
            }
            "junk-e-mail" | "junk email" | "junk" | "spam" => Self::Junk,
            "archiv" | "archive" => Self::Archive,
            "kalender" | "calendar" => Self::Calendar,
            "kontakte" | "contacts" => Self::Contacts,
            "aufgaben" | "tasks" => Self::Tasks,
            "notizen" | "notes" => Self::Notes,
            "sync issues" | "synchronisierungsprobleme" => Self::SyncIssues,
            _ if has_subfolders && n.contains("search") => Self::Search,
            _ => Self::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "Posteingang",
            Self::Sent => "Gesendet",
            Self::Drafts => "Entwürfe",
            Self::Deleted => "Gelöscht",
            Self::Junk => "Junk",
            Self::Archive => "Archiv",
            Self::Calendar => "Kalender",
            Self::Contacts => "Kontakte",
            Self::Tasks => "Aufgaben",
            Self::Notes => "Notizen",
            Self::SyncIssues => "Synchronisierung",
            Self::Search => "Suche",
            Self::Other => "Ordner",
        }
    }

    pub fn is_calendar(self) -> bool {
        matches!(self, Self::Calendar)
    }

    pub fn is_contacts(self) -> bool {
        matches!(self, Self::Contacts)
    }

    pub fn is_system_excluded(self) -> bool {
        matches!(
            self,
            Self::SyncIssues | Self::Search | Self::Tasks | Self::Notes
        )
    }
}

/// A typed MAPI property value. Times are Unix seconds (UTC).
#[derive(Debug, Clone, PartialEq)]
pub enum MapiValue {
    Null,
    Bool(bool),
    I32(i32),
    I64(i64),
    F64(f64),
    Str(String),
    Bytes(Vec<u8>),
    Time(i64),
    Strings(Vec<String>),
    Binaries(Vec<Vec<u8>>),
}

impl MapiValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::I32(v) => Some(*v),
            Self::I64(v) => i32::try_from(*v).ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            Self::I32(v) => Some(*v != 0),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_time(&self) -> Option<i64> {
        match self {
            Self::Time(v) => Some(*v),
            Self::I64(v) => Some(*v),
            _ => None,
        }
    }
}

/// A MAPI recipient row.
#[derive(Debug, Clone, Default)]
pub struct MapiRecipient {
    pub properties: BTreeMap<u16, MapiValue>,
}

impl MapiRecipient {
    pub fn get(&self, id: u16) -> Option<&MapiValue> {
        self.properties.get(&id)
    }

    pub fn string(&self, id: u16) -> Option<&str> {
        self.get(id).and_then(MapiValue::as_str)
    }

    pub fn i32(&self, id: u16) -> Option<i32> {
        self.get(id).and_then(MapiValue::as_i32)
    }

    pub fn time(&self, id: u16) -> Option<i64> {
        self.get(id).and_then(MapiValue::as_time)
    }

    pub fn smtp_address(&self) -> Option<&str> {
        self.string(0x39FE)
            .or_else(|| self.string(0x3003))
            .filter(|s| s.contains('@'))
    }
}

/// A MAPI attachment.
#[derive(Debug, Clone, Default)]
pub struct MapiAttachment {
    pub properties: BTreeMap<u16, MapiValue>,
    pub data: Option<Vec<u8>>,
    pub embedded: Option<Box<MapiItem>>,
}

impl MapiAttachment {
    pub fn get(&self, id: u16) -> Option<&MapiValue> {
        self.properties.get(&id)
    }

    pub fn string(&self, id: u16) -> Option<&str> {
        self.get(id).and_then(MapiValue::as_str)
    }

    pub fn filename(&self) -> Option<&str> {
        self.string(0x3707).or_else(|| self.string(0x3704))
    }

    pub fn mime_type(&self) -> Option<&str> {
        self.string(0x370E)
    }

    pub fn content_id(&self) -> Option<&str> {
        self.string(0x3712)
    }

    pub fn is_inline(&self) -> bool {
        self.content_id().is_some()
    }
}

/// A normalised MAPI item, independent of the PST backend.
#[derive(Debug, Clone, Default)]
pub struct MapiItem {
    pub properties: BTreeMap<u16, MapiValue>,
    pub recipients: Vec<MapiRecipient>,
    pub attachments: Vec<MapiAttachment>,
    pub warnings: Vec<String>,
}

impl MapiItem {
    pub fn get(&self, id: u16) -> Option<&MapiValue> {
        self.properties.get(&id)
    }

    pub fn string(&self, id: u16) -> Option<&str> {
        self.get(id).and_then(MapiValue::as_str)
    }

    pub fn i32(&self, id: u16) -> Option<i32> {
        self.get(id).and_then(MapiValue::as_i32)
    }

    pub fn bool(&self, id: u16) -> Option<bool> {
        self.get(id).and_then(MapiValue::as_bool)
    }

    pub fn bytes(&self, id: u16) -> Option<&[u8]> {
        self.get(id).and_then(MapiValue::as_bytes)
    }

    pub fn time(&self, id: u16) -> Option<i64> {
        self.get(id).and_then(MapiValue::as_time)
    }

    pub fn message_class(&self) -> &str {
        self.string(0x001A).unwrap_or("IPM.Note")
    }

    pub fn subject(&self) -> &str {
        self.string(0x0037).unwrap_or("")
    }

    pub fn body(&self) -> Option<&str> {
        self.string(0x1000)
    }

    pub fn html(&self) -> Option<&[u8]> {
        self.bytes(0x1013)
    }

    pub fn rtf_compressed(&self) -> Option<&[u8]> {
        self.bytes(0x1009)
    }

    pub fn transport_headers(&self) -> Option<&str> {
        self.string(0x007D)
    }

    pub fn message_flags(&self) -> i32 {
        self.i32(0x0E07).unwrap_or(0)
    }

    pub fn categories(&self) -> Vec<String> {
        match self.get(0x368A) {
            Some(MapiValue::Strings(v)) => v.clone(),
            Some(MapiValue::Str(s)) => s
                .split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Metadata captured during the scan, without loading item bodies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceItem {
    /// SHA-256 over store GUID, node id and a content fingerprint.
    pub source_id: String,
    /// Serialised MAPI EntryID, used to reopen the item.
    #[serde(skip)]
    pub entry_id: Vec<u8>,
    pub node_id: u32,
    pub folder_path: String,
    pub item_kind: ItemKind,
    pub message_class: String,
    pub subject: String,
    pub size_bytes: u64,
    pub timestamp: Option<i64>,
    pub unread: bool,
}

/// Folder node of the scanned PST tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannedFolder {
    #[serde(skip)]
    pub entry_id: Vec<u8>,
    pub node_id: u32,
    pub name: String,
    pub path: String,
    pub kind: FolderKind,
    pub item_count: usize,
    pub byte_size: u64,
    pub selected: bool,
    pub children: Vec<ScannedFolder>,
}

impl ScannedFolder {
    pub fn kind_name(&self) -> &'static str {
        self.kind.as_str()
    }

    pub fn total_items(&self) -> usize {
        self.item_count
            + self
                .children
                .iter()
                .map(ScannedFolder::total_items)
                .sum::<usize>()
    }

    pub fn total_bytes(&self) -> u64 {
        self.byte_size
            + self
                .children
                .iter()
                .map(ScannedFolder::total_bytes)
                .sum::<u64>()
    }
}

/// Result of a read-only PST scan.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScanResult {
    pub store_name: String,
    pub store_guid: String,
    pub file_size: u64,
    pub folders: Vec<ScannedFolder>,
    pub items: Vec<SourceItem>,
    pub warnings: Vec<String>,
}

/// Fidelity classification for a rendered item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fidelity {
    Exact,
    Reconstructed,
    Converted,
    Degraded,
    Unsupported,
}

impl Fidelity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Reconstructed => "reconstructed",
            Self::Converted => "converted",
            Self::Degraded => "degraded",
            Self::Unsupported => "unsupported",
        }
    }
}

/// A rendered target object.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub fidelity: Fidelity,
    pub warnings: Vec<String>,
    /// Suggested DAV resource name (without collection URL).
    pub resource_name: Option<String>,
}

/// Where an item goes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TargetRef {
    ImapFolder(String),
    CalDav(String),
    CardDav(String),
}

impl TargetRef {
    pub fn as_str(&self) -> &str {
        match self {
            Self::ImapFolder(v) | Self::CalDav(v) | Self::CardDav(v) => v,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::ImapFolder(_) => "imap",
            Self::CalDav(_) => "caldav",
            Self::CardDav(_) => "carddav",
        }
    }
}

/// Target account configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImapConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub tls: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DavConfig {
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub calendar_url: String,
    #[serde(default)]
    pub contacts_url: String,
    #[serde(default)]
    pub user: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetConfig {
    pub imap: ImapConfig,
    pub dav: DavConfig,
}

/// A single planned item.
#[derive(Debug, Clone)]
pub struct PlannedItem {
    pub source: SourceItem,
    pub target: TargetRef,
}

/// Immutable migration plan produced by selection + mapping.
#[derive(Debug, Clone)]
pub struct MigrationPlan {
    pub source_path: std::path::PathBuf,
    pub plan_hash: String,
    pub folders: Vec<ScannedFolder>,
    pub items: Vec<PlannedItem>,
}

impl MigrationPlan {
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut mail = 0;
        let mut cal = 0;
        let mut contacts = 0;
        for item in &self.items {
            match item.source.item_kind {
                ItemKind::Mail => mail += 1,
                ItemKind::Appointment => cal += 1,
                ItemKind::Contact | ItemKind::DistributionList => contacts += 1,
                _ => {}
            }
        }
        (mail, cal, contacts)
    }

    pub fn total_bytes(&self) -> u64 {
        self.items.iter().map(|i| i.source.size_bytes).sum()
    }
}

/// Outcome of an IMAP append.
#[derive(Debug, Clone, Default)]
pub struct AppendResult {
    pub uid_validity: Option<u32>,
    pub uid: Option<u32>,
    pub bytes: u64,
}

/// Outcome of a DAV PUT.
#[derive(Debug, Clone, Default)]
pub struct DavResult {
    pub status: u16,
    pub etag: Option<String>,
    pub href: String,
}

/// Engine progress event.
#[derive(Debug, Clone)]
pub enum ProgressEvent {
    FolderStarted {
        target: String,
        total: usize,
    },
    ItemDone {
        source_id: String,
        target: String,
        state: &'static str,
    },
    Warning {
        source_id: String,
        message: String,
    },
    FolderFinished {
        target: String,
        done: usize,
        failed: usize,
    },
}

/// Validate a target reference for the configured account.
pub fn validate_target(target: &TargetRef) -> Result<()> {
    match target {
        TargetRef::ImapFolder(name) if name.trim().is_empty() => Err(Error::new(
            ErrorCode::TargetInvalid,
            "Leerer IMAP-Zielordner",
        )),
        TargetRef::CalDav(url) | TargetRef::CardDav(url) if !url.starts_with("https://") => Err(
            Error::new(ErrorCode::TargetInvalid, "DAV-Ziel muss HTTPS verwenden"),
        ),
        _ => Ok(()),
    }
}
