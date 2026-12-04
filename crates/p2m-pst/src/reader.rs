//! Read-only PST access built on `outlook-pst`.
//!
//! The crate's public `Store` is object-safe but erases the concrete message
//! type, and attachment data is only reachable through `UnicodeMessage` /
//! `AnsiMessage`. We therefore keep the concrete store and open messages
//! through the concrete message readers.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use outlook_pst::ltp::prop_context::{PropertyValue, String8Value};
use outlook_pst::ltp::table_context::{TableContext, TableRowColumnValue};
use outlook_pst::messaging::attachment::{
    AnsiAttachment, Attachment, AttachmentData, UnicodeAttachment,
};
use outlook_pst::messaging::folder::Folder;
use outlook_pst::messaging::message::{AnsiMessage, Message, MessageProperties, UnicodeMessage};
use outlook_pst::messaging::store::{AnsiStore, EntryId, Store, StoreProperties, UnicodeStore};
use outlook_pst::ndb::node_id::NodeId;
use outlook_pst::{AnsiPstFile, UnicodePstFile};
use p2m_core::domain::{
    FolderKind, ItemKind, MapiAttachment, MapiItem, MapiRecipient, MapiValue, ScanResult,
    ScannedFolder, SourceItem,
};
use p2m_core::error::{Error, ErrorCode, Result};
use sha2::{Digest, Sha256};

const DISPLAY_NAME: u16 = 0x3001;
const MESSAGE_CLASS: u16 = 0x001A;
const SUBJECT: u16 = 0x0037;
const MESSAGE_SIZE: u16 = 0x0E08;
const MESSAGE_FLAGS: u16 = 0x0E07;
const DELIVERY_TIME: u16 = 0x0E06;
const SENT_TIME: u16 = 0x0039;
const CREATION_TIME: u16 = 0x3007;
const ATTACH_NUMBER: u16 = 0x0E21;
const ATTACH_METHOD: u16 = 0x3705;

/// A read-only handle to one PST/OST file.
pub struct PstReader {
    path: PathBuf,
    backend: Backend,
    store_name: String,
    store_guid: String,
    file_size: u64,
}

enum Backend {
    Unicode(Rc<UnicodeStore>),
    Ansi(Rc<AnsiStore>),
}

enum MessageRef {
    Unicode(Rc<UnicodeMessage>),
    Ansi(Rc<AnsiMessage>),
}

impl MessageRef {
    fn properties(&self) -> &MessageProperties {
        match self {
            Self::Unicode(m) => m.properties(),
            Self::Ansi(m) => m.properties(),
        }
    }

    fn trait_object(&self) -> &dyn Message {
        match self {
            Self::Unicode(m) => m.as_ref(),
            Self::Ansi(m) => m.as_ref(),
        }
    }
}

impl Backend {
    fn store(&self) -> &dyn Store {
        match self {
            Self::Unicode(s) => s.as_ref(),
            Self::Ansi(s) => s.as_ref(),
        }
    }

    fn properties(&self) -> &StoreProperties {
        match self {
            Self::Unicode(s) => s.properties(),
            Self::Ansi(s) => s.properties(),
        }
    }

    fn open_message(&self, entry: &EntryId) -> Result<MessageRef> {
        match self {
            Self::Unicode(store) => UnicodeMessage::read(store.clone(), entry, None)
                .map(MessageRef::Unicode)
                .map_err(pst_error),
            Self::Ansi(store) => AnsiMessage::read(store.clone(), entry, None)
                .map(MessageRef::Ansi)
                .map_err(pst_error),
        }
    }
}

impl PstReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file_size = std::fs::metadata(&path)
            .map_err(|error| {
                Error::new(ErrorCode::PstLocked, format!("Datei nicht lesbar: {error}"))
            })?
            .len();
        let backend = match UnicodePstFile::open(&path) {
            Ok(pst) => {
                let store = UnicodeStore::read(Rc::new(pst)).map_err(pst_error)?;
                Backend::Unicode(store)
            }
            Err(unicode_err) => match AnsiPstFile::open(&path) {
                Ok(pst) => {
                    let store = AnsiStore::read(Rc::new(pst)).map_err(pst_error)?;
                    Backend::Ansi(store)
                }
                Err(ansi_err) => {
                    let code = if is_access_error(&unicode_err) || is_access_error(&ansi_err) {
                        ErrorCode::PstLocked
                    } else {
                        ErrorCode::PstNotPst
                    };
                    return Err(Error::new(
                        code,
                        format!("Keine PST/OST-Datei: {unicode_err} / {ansi_err}"),
                    ));
                }
            },
        };

        let props = backend.properties();
        let store_name_value =
            property_to_mapi(props.get(DISPLAY_NAME).unwrap_or(&PropertyValue::Null));
        let store_name = store_name_value
            .as_ref()
            .and_then(MapiValue::as_str)
            .unwrap_or("PST")
            .to_string();
        let store_guid = props
            .get(0x0FF9)
            .and_then(|v| match v {
                PropertyValue::Binary(b) => Some(hex::encode(b.buffer())),
                _ => None,
            })
            .unwrap_or_else(|| "unknown".to_string());

        Ok(Self {
            path,
            backend,
            store_name,
            store_guid,
            file_size,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn store_name(&self) -> &str {
        &self.store_name
    }

    pub fn store_guid(&self) -> &str {
        &self.store_guid
    }

    pub fn scan(&self) -> Result<ScanResult> {
        let store = self.backend.store();
        let root_entry = store
            .properties()
            .ipm_sub_tree_entry_id()
            .map_err(pst_error)?;
        let root = store.open_folder(&root_entry).map_err(pst_error)?;
        let mut result = ScanResult {
            store_name: self.store_name.clone(),
            store_guid: self.store_guid.clone(),
            file_size: self.file_size,
            ..Default::default()
        };
        let mut visited = HashSet::new();
        let root_folder = self.walk_folder(root, "", 0, &mut result, &mut visited)?;
        result.folders = root_folder.children;
        Ok(result)
    }

    fn walk_folder(
        &self,
        folder: Rc<dyn Folder>,
        parent_path: &str,
        depth: usize,
        result: &mut ScanResult,
        visited: &mut HashSet<u32>,
    ) -> Result<ScannedFolder> {
        if depth > 64 {
            result
                .warnings
                .push("Ordnerbaum tiefer als 64 Ebenen abgeschnitten".to_string());
            return Ok(empty_folder("…", parent_path));
        }
        let node = folder.properties().node_id();
        if !visited.insert(u32::from(node)) {
            result
                .warnings
                .push(format!("Ordnerzyklus erkannt: {}", parent_path));
            return Ok(empty_folder("…", parent_path));
        }
        let name = folder
            .properties()
            .display_name()
            .unwrap_or_else(|_| format!("Ordner-{}", u32::from(node)));
        let path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        let content_count = folder.properties().content_count().unwrap_or(0).max(0) as usize;

        let contents = folder.contents_table().cloned();
        let (items, unreadable) = if let Some(ctx) = contents {
            self.scan_contents(&ctx, &path)?
        } else {
            (Vec::new(), 0)
        };
        if unreadable > 0 {
            result.warnings.push(format!(
                "Ordner {path}: {unreadable} Element(e) konnten nicht geöffnet werden; der Import meldet sie als Fehler."
            ));
        }
        if content_count > items.len() {
            result.warnings.push(format!(
                "Ordner {path}: PST meldet {content_count} Element(e), {} sind lesbar; die Datei ist möglicherweise beschädigt.",
                items.len()
            ));
        }
        let byte_size = items.iter().map(|i| i.size_bytes).sum();

        let mut children = Vec::new();
        if let Some(hierarchy) = folder.hierarchy_table().cloned() {
            for row in hierarchy.rows_matrix() {
                let Some(child_entry) = row_entry_id(&hierarchy, row, self.backend.properties())?
                else {
                    continue;
                };
                let Some(child_name) = row_string(&hierarchy, row, DISPLAY_NAME)? else {
                    continue;
                };
                match self.backend.store().open_folder(&child_entry) {
                    Ok(child) => {
                        let child_node = u32::from(child.properties().node_id());
                        if visited.contains(&child_node) {
                            continue;
                        }
                        match self.walk_folder(child, &path, depth + 1, result, visited) {
                            Ok(mut f) => {
                                if f.name == "…" {
                                    f.name = child_name;
                                }
                                children.push(f);
                            }
                            Err(e) => result
                                .warnings
                                .push(format!("Unterordner {path}/{child_name}: {}", e.message)),
                        }
                    }
                    Err(e) => result
                        .warnings
                        .push(format!("Ordner {path}/{child_name} nicht lesbar: {e}")),
                }
            }
        }

        let kind = FolderKind::from_name(&name, !children.is_empty());
        result.items.extend(items);
        Ok(ScannedFolder {
            entry_id: Vec::new(),
            node_id: u32::from(node),
            name,
            path,
            kind,
            item_count: content_count,
            byte_size,
            selected: !kind.is_system_excluded(),
            children,
        })
    }

    fn scan_contents(
        &self,
        ctx: &Rc<dyn TableContext>,
        folder_path: &str,
    ) -> Result<(Vec<SourceItem>, usize)> {
        let mut items = Vec::new();
        let mut unreadable = 0usize;
        for row in ctx.rows_matrix() {
            let entry = match row_entry_id(ctx, row, self.backend.properties()) {
                Ok(Some(e)) => e,
                Ok(None) => continue,
                Err(e) => {
                    eprintln!("scan: entry id failed in {folder_path}: {e}");
                    continue;
                }
            };
            let bytes = Vec::<u8>::try_from(&entry).unwrap_or_default();
            let node = u32::from(entry.node_id());
            // Read the row once. Content tables often omit PR_MESSAGE_CLASS
            // (and sometimes the subject); open the message as a fallback
            // instead of dropping every item whose class column is absent.
            let row_props = row_properties(ctx, row).unwrap_or_default();
            let opened = self.backend.open_message(&entry).ok();
            let open_failed = opened.is_none();
            let message_prop = |id: u16| {
                opened
                    .as_ref()
                    .and_then(|m| m.properties().get(id))
                    .and_then(property_to_mapi)
            };
            let class = row_props
                .get(&MESSAGE_CLASS)
                .and_then(MapiValue::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| {
                    message_prop(MESSAGE_CLASS).and_then(|v| v.as_str().map(ToOwned::to_owned))
                })
                .unwrap_or_else(|| "IPM.Note".to_string());
            let kind = ItemKind::from_message_class(&class);
            if open_failed
                && matches!(
                    kind,
                    ItemKind::Mail | ItemKind::Appointment | ItemKind::Contact
                )
            {
                unreadable += 1;
            }
            let subject = row_props
                .get(&SUBJECT)
                .and_then(MapiValue::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| message_prop(SUBJECT).and_then(|v| v.as_str().map(ToOwned::to_owned)))
                .unwrap_or_default();
            let size = row_props
                .get(&MESSAGE_SIZE)
                .and_then(MapiValue::as_i32)
                .or_else(|| message_prop(MESSAGE_SIZE).and_then(|v| v.as_i32()))
                .unwrap_or(0)
                .max(0);
            let flags = row_props
                .get(&MESSAGE_FLAGS)
                .and_then(MapiValue::as_i32)
                .or_else(|| message_prop(MESSAGE_FLAGS).and_then(|v| v.as_i32()))
                .unwrap_or(0);
            let timestamp = row_props
                .get(&DELIVERY_TIME)
                .and_then(MapiValue::as_time)
                .or_else(|| row_props.get(&SENT_TIME).and_then(MapiValue::as_time))
                .or_else(|| row_props.get(&CREATION_TIME).and_then(MapiValue::as_time))
                .or_else(|| message_prop(DELIVERY_TIME).and_then(|v| v.as_time()))
                .or_else(|| message_prop(SENT_TIME).and_then(|v| v.as_time()))
                .or_else(|| message_prop(CREATION_TIME).and_then(|v| v.as_time()));
            let mut hasher = Sha256::new();
            hasher.update(self.store_guid.as_bytes());
            hasher.update(entry.record_key());
            hasher.update(node.to_le_bytes());
            let source_id = hex::encode(hasher.finalize());
            items.push(SourceItem {
                source_id,
                entry_id: bytes,
                node_id: node,
                folder_path: folder_path.to_string(),
                item_kind: kind,
                message_class: class,
                subject,
                size_bytes: size as u64,
                timestamp,
                unread: flags & 0x0000_0001 == 0,
            });
        }
        Ok((items, unreadable))
    }

    /// Read one complete item, including recipients and attachment payloads.
    pub fn read_item(&self, item: &SourceItem) -> Result<MapiItem> {
        let entry = EntryId::try_from(item.entry_id.as_slice()).map_err(|e| item_error(item, e))?;
        // The folder scan already succeeded. A message that cannot be opened is
        // an item-level failure (PST-202), not fatal structural damage (PST-103).
        let message = self
            .backend
            .open_message(&entry)
            .map_err(|e| item_error(item, e.message))?;
        let props = message.properties();
        let mut mapi = MapiItem::default();
        for (id, value) in props.iter() {
            if let Some(v) = property_to_mapi(value) {
                mapi.properties.insert(*id, v);
            }
        }

        if let Some(table) = message.trait_object().recipient_table() {
            for row in table.rows_matrix() {
                if let Ok(props) = row_properties(table, row) {
                    mapi.recipients.push(MapiRecipient { properties: props });
                }
            }
        }

        if let Some(table) = message.trait_object().attachment_table() {
            for (index, row) in table.rows_matrix().enumerate() {
                let props = match row_properties(table, row) {
                    Ok(p) => p,
                    Err(e) => {
                        mapi.warnings
                            .push(format!("Anhang {} nicht lesbar: {}", index + 1, e));
                        continue;
                    }
                };
                let number = props
                    .get(&ATTACH_NUMBER)
                    .and_then(value_i32)
                    .map(|v| v.max(1) as u32)
                    .unwrap_or((index + 1) as u32);
                let method = props.get(&ATTACH_METHOD).and_then(value_i32).unwrap_or(1);
                // The attachment table row id is the attachment object's NID
                // (NID type 0x05); PR_ATTACH_NUM is the 1-based ordinal, not
                // the subnode index.
                let mut attachment = MapiAttachment {
                    properties: props,
                    data: None,
                    embedded: None,
                };
                if method == 1 || method == 5 || method == 6 {
                    let node = NodeId::from(u32::from(row.id()));
                    match &message {
                        MessageRef::Unicode(m) => {
                            match UnicodeAttachment::read(m.clone(), node, None) {
                                Ok(att) => self.fill_attachment(&mut attachment, att.as_ref()),
                                Err(e) => mapi.warnings.push(format!("Anhang {}: {}", number, e)),
                            }
                        }
                        MessageRef::Ansi(m) => match AnsiAttachment::read(m.clone(), node, None) {
                            Ok(att) => self.fill_attachment(&mut attachment, att.as_ref()),
                            Err(e) => mapi.warnings.push(format!("Anhang {}: {}", number, e)),
                        },
                    }
                }
                if attachment.data.is_some() || attachment.embedded.is_some() {
                    mapi.attachments.push(attachment);
                }
            }
        }

        Ok(mapi)
    }

    fn fill_attachment(&self, out: &mut MapiAttachment, att: &dyn Attachment) {
        for (id, value) in att.properties().iter() {
            if let Some(v) = property_to_mapi(value) {
                out.properties.insert(*id, v);
            }
        }
        match att.data() {
            Some(AttachmentData::Binary(b)) => out.data = Some(b.buffer().to_vec()),
            Some(AttachmentData::Message(msg)) => {
                let mut nested = MapiItem::default();
                for (id, value) in msg.properties().iter() {
                    if let Some(v) = property_to_mapi(value) {
                        nested.properties.insert(*id, v);
                    }
                }
                if let Some(table) = msg.recipient_table() {
                    for row in table.rows_matrix() {
                        if let Ok(props) = row_properties(table, row) {
                            nested.recipients.push(MapiRecipient { properties: props });
                        }
                    }
                }
                out.embedded = Some(Box::new(nested));
            }
            None => {}
        }
    }
}

impl p2m_core::engine::ItemSource for PstReader {
    fn read_item(&self, item: &SourceItem) -> Result<MapiItem> {
        PstReader::read_item(self, item)
    }
}

fn empty_folder(name: &str, parent: &str) -> ScannedFolder {
    ScannedFolder {
        entry_id: Vec::new(),
        node_id: 0,
        name: name.to_string(),
        path: if parent.is_empty() {
            name.to_string()
        } else {
            format!("{parent}/{name}")
        },
        kind: FolderKind::Other,
        item_count: 0,
        byte_size: 0,
        selected: false,
        children: Vec::new(),
    }
}

fn row_entry_id(
    _ctx: &Rc<dyn TableContext>,
    row: &outlook_pst::ltp::table_context::TableRowData,
    store: &StoreProperties,
) -> Result<Option<EntryId>> {
    // The table row id is the node id in this store. `outlook-pst`'s own
    // browse example builds EntryIDs exactly this way; PR_ENTRYID is not
    // guaranteed to be present or even to be the right column.
    let node = u32::from(row.id());
    if node == 0 {
        return Ok(None);
    }
    store
        .make_entry_id(NodeId::from(node))
        .map(Some)
        .map_err(|e| Error::new(ErrorCode::PstItemUnreadable, e.to_string()))
}

fn row_string(
    ctx: &Rc<dyn TableContext>,
    row: &outlook_pst::ltp::table_context::TableRowData,
    prop: u16,
) -> Result<Option<String>> {
    Ok(row_value(ctx, row, prop)?.and_then(|v| match v {
        PropertyValue::Unicode(u) => Some(sanitize_string(&u.to_string())),
        PropertyValue::String8(s) => Some(sanitize_string(&decode_string8(&s))),
        _ => None,
    }))
}

fn row_value(
    ctx: &Rc<dyn TableContext>,
    row: &outlook_pst::ltp::table_context::TableRowData,
    prop: u16,
) -> Result<Option<PropertyValue>> {
    let columns = ctx.context().columns();
    let index = match columns.iter().position(|c| c.prop_id() == prop) {
        Some(i) => i,
        None => return Ok(None),
    };
    let values = row
        .columns(ctx.context())
        .map_err(|e| Error::new(ErrorCode::PstDamaged, e.to_string()))?;
    let Some(Some(value)) = values.get(index) else {
        return Ok(None);
    };
    let prop_type = columns[index].prop_type();
    match value {
        TableRowColumnValue::Small(v) => Ok(Some(v.clone())),
        other => ctx
            .read_column(other, prop_type)
            .map(Some)
            .map_err(|e| Error::new(ErrorCode::PstDamaged, e.to_string())),
    }
}

fn row_properties(
    ctx: &Rc<dyn TableContext>,
    row: &outlook_pst::ltp::table_context::TableRowData,
) -> std::result::Result<BTreeMap<u16, MapiValue>, String> {
    let columns = ctx.context().columns();
    let values = row.columns(ctx.context()).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for (index, value) in values.iter().enumerate() {
        let Some(value) = value else { continue };
        let prop_type = columns[index].prop_type();
        let value = match value {
            TableRowColumnValue::Small(v) => Ok(v.clone()),
            other => ctx.read_column(other, prop_type),
        };
        if let Ok(v) = value {
            if let Some(mapped) = property_to_mapi(&v) {
                out.insert(columns[index].prop_id(), mapped);
            }
        }
    }
    Ok(out)
}

fn property_to_mapi(value: &PropertyValue) -> Option<MapiValue> {
    Some(match value {
        PropertyValue::Null => MapiValue::Null,
        PropertyValue::Integer16(v) => MapiValue::I32(*v as i32),
        PropertyValue::Integer32(v) => MapiValue::I32(*v),
        PropertyValue::Integer64(v) => MapiValue::I64(*v),
        PropertyValue::Floating32(v) => MapiValue::F64(*v as f64),
        PropertyValue::Floating64(v) => MapiValue::F64(*v),
        PropertyValue::Currency(v) => MapiValue::I64(*v),
        PropertyValue::Boolean(v) => MapiValue::Bool(*v),
        PropertyValue::String8(v) => MapiValue::Str(sanitize_string(&decode_string8(v))),
        PropertyValue::Unicode(v) => MapiValue::Str(sanitize_string(&trim_nul(&v.to_string()))),
        PropertyValue::Time(v) => MapiValue::Time(filetime_to_unix(*v)),
        PropertyValue::Binary(v) => MapiValue::Bytes(v.buffer().to_vec()),
        PropertyValue::MultipleUnicode(v) => MapiValue::Strings(
            v.iter()
                .map(|s| sanitize_string(&trim_nul(&s.to_string())))
                .collect(),
        ),
        PropertyValue::MultipleString8(v) => MapiValue::Strings(
            v.iter()
                .map(|s| sanitize_string(&decode_string8(s)))
                .collect(),
        ),
        PropertyValue::MultipleBinary(v) => {
            MapiValue::Binaries(v.iter().map(|b| b.buffer().to_vec()).collect())
        }
        PropertyValue::MultipleInteger32(v) => {
            MapiValue::I64(v.first().copied().unwrap_or(0) as i64)
        }
        _ => return None,
    })
}

fn value_i32(value: &MapiValue) -> Option<i32> {
    value.as_i32()
}

fn decode_string8(value: &String8Value) -> String {
    let mut out = String::new();
    for &byte in value.buffer() {
        if byte == 0 {
            continue;
        }
        out.push(cp1252(byte));
    }
    out.trim_end_matches('\0').to_string()
}

fn cp1252(byte: u8) -> char {
    match byte {
        0x80 => '€',
        0x82 => '‚',
        0x83 => 'ƒ',
        0x84 => '„',
        0x85 => '…',
        0x86 => '†',
        0x87 => '‡',
        0x88 => 'ˆ',
        0x89 => '‰',
        0x8A => 'Š',
        0x8B => '‹',
        0x8C => 'Œ',
        0x8E => 'Ž',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x98 => '˜',
        0x99 => '™',
        0x9A => 'š',
        0x9B => '›',
        0x9C => 'œ',
        0x9E => 'ž',
        0x9F => 'Ÿ',
        b => b as char,
    }
}

fn trim_nul(value: &str) -> String {
    value.trim_end_matches('\0').to_string()
}

fn sanitize_string(value: &str) -> String {
    value
        .chars()
        .filter(|c| *c == '\n' || *c == '\r' || *c == '\t' || !c.is_control())
        .collect()
}

fn filetime_to_unix(value: i64) -> i64 {
    if value == 0 {
        return 0;
    }
    value / 10_000_000 - 11_644_473_600
}

fn pst_error(error: impl std::fmt::Display) -> Error {
    Error::new(ErrorCode::PstDamaged, error.to_string())
}

fn is_access_error(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_ACCESS_DENIED / ERROR_SHARING_VIOLATION
        matches!(error.raw_os_error(), Some(5) | Some(32))
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn item_label(item: &SourceItem) -> String {
    let folder = item.folder_path.trim();
    let subject = item.subject.trim();
    match (folder.is_empty(), subject.is_empty()) {
        (false, false) => format!("{folder} · {subject}"),
        (false, true) => folder.to_string(),
        (true, false) => subject.to_string(),
        (true, true) => item.source_id.clone(),
    }
}

fn item_error(item: &SourceItem, error: impl std::fmt::Display) -> Error {
    Error::new(
        ErrorCode::PstItemUnreadable,
        format!("{}: {error}", item_label(item)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use outlook_pst::messaging::store::StoreRecordKey;

    fn temp_pst(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("p2m-reader-{name}-{}.pst", std::process::id()));
        std::fs::write(&path, bytes).expect("PST-Fixture schreiben");
        path
    }

    #[test]
    fn missing_message_node_is_item_error_not_structural_damage() {
        let path = temp_pst(
            "missing-node",
            include_bytes!("../../p2m-app/tests/fixtures/mail-sample.pst"),
        );

        let reader = PstReader::open(&path).expect("PST öffnen");
        let scan = reader.scan().expect("PST scannen");
        let mut item = scan
            .items
            .into_iter()
            .find(|item| item.item_kind == ItemKind::Mail)
            .expect("Mail-Fixture");
        let entry = EntryId::try_from(item.entry_id.as_slice()).expect("EntryID");
        let missing = EntryId::new(
            StoreRecordKey::new(*entry.record_key()),
            NodeId::from(u32::from(entry.node_id()) | 0x7FFF_FFE0),
        );
        item.entry_id = Vec::<u8>::try_from(&missing).expect("EntryID serialisieren");

        let error = reader
            .read_item(&item)
            .expect_err("fehlender Knoten muss scheitern");
        assert_eq!(
            error.code,
            ErrorCode::PstItemUnreadable,
            "ungültig: {}",
            error.message
        );
        assert!(
            error.message.contains(&item.folder_path) && error.message.contains(&item.subject),
            "Kontext fehlt: {}",
            error.message
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn appointments_without_subnode_tree_are_readable() {
        let path = temp_pst(
            "appointments-no-subnode",
            include_bytes!("../../p2m-app/tests/fixtures/appointments-no-subnode.pst"),
        );

        let reader = PstReader::open(&path).expect("PST öffnen");
        let scan = reader.scan().expect("PST scannen");
        assert!(
            scan.warnings.is_empty(),
            "Termine ohne Sub-Node-Tree dürfen keine Scan-Warnung erzeugen: {:?}",
            scan.warnings
        );
        let appointments: Vec<_> = scan
            .items
            .iter()
            .filter(|item| {
                item.item_kind == ItemKind::Appointment && item.subject == "Pfingstsonntag"
            })
            .collect();
        assert_eq!(appointments.len(), 7, "sieben Termine erwartet");

        for item in appointments {
            let mapi = reader
                .read_item(item)
                .expect("Termin ohne Sub-Node-Tree muss lesbar sein");
            assert_eq!(
                mapi.properties.get(&SUBJECT).and_then(MapiValue::as_str),
                Some("Pfingstsonntag")
            );
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_reported_as_locked_or_unreadable() {
        let path = std::env::temp_dir().join(format!(
            "p2m-reader-missing-file-{}.pst",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let error = match PstReader::open(&path) {
            Ok(_) => panic!("fehlende Datei darf nicht geöffnet werden"),
            Err(error) => error,
        };
        assert_eq!(error.code, ErrorCode::PstLocked);
        assert!(error.message.contains("nicht lesbar"));
    }

    #[test]
    fn truncated_pst_is_reported_as_possibly_damaged() {
        let data = include_bytes!("../../p2m-app/tests/fixtures/mail-sample.pst");
        let path = temp_pst("truncated", &data[..data.len() * 55 / 100]);

        let reader = PstReader::open(&path).expect("PST öffnen");
        let scan = reader.scan().expect("PST scannen");
        assert!(
            scan.warnings
                .iter()
                .any(|warning| warning.contains("möglicherweise beschädigt")),
            "Warnung fehlt: {:?}",
            scan.warnings
        );

        let _ = std::fs::remove_file(&path);
    }
}
