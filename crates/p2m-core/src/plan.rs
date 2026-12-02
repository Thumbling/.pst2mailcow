//! Deterministic plan construction shared by CLI and GUI.

use crate::config::RunConfig;
use crate::domain::{
    ItemKind, MigrationPlan, PlannedItem, ScanResult, ScannedFolder, SourceItem, TargetRef,
};
use crate::engine::plan_hash;
use crate::error::{Error, ErrorCode, Result};

/// Build a plan from a scan and an explicit include/exclude selection.
pub fn build_plan(
    scan: &ScanResult,
    source_path: std::path::PathBuf,
    include: &[String],
    exclude: &[String],
    calendar_url: &str,
    contacts_url: &str,
    limit: Option<usize>,
) -> Result<MigrationPlan> {
    if calendar_url.trim().is_empty() || contacts_url.trim().is_empty() {
        return Err(Error::new(
            ErrorCode::ConfigInvalid,
            "Kalender- und Kontakt-URL sind erforderlich",
        ));
    }
    let mut items = Vec::new();
    for item in &scan.items {
        if !folder_selected(&item.folder_path, include, exclude) {
            continue;
        }
        let target = match item.item_kind {
            ItemKind::Mail => TargetRef::ImapFolder(map_mail_folder(&item.folder_path)),
            ItemKind::Appointment => TargetRef::CalDav(calendar_url.to_string()),
            ItemKind::Contact => TargetRef::CardDav(contacts_url.to_string()),
            _ => continue,
        };
        items.push(PlannedItem {
            source: item.clone(),
            target,
        });
    }
    if let Some(limit) = limit {
        items.truncate(limit);
    }
    let pairs: Vec<(SourceItem, TargetRef)> = items
        .iter()
        .map(|i| (i.source.clone(), i.target.clone()))
        .collect();
    Ok(MigrationPlan {
        source_path,
        plan_hash: plan_hash(&pairs),
        folders: scan.folders.clone(),
        items,
    })
}

/// Build a plan from a run configuration.
pub fn build_from_config(scan: &ScanResult, config: &RunConfig) -> Result<MigrationPlan> {
    let dav = config
        .dav
        .as_ref()
        .ok_or_else(|| Error::new(ErrorCode::ConfigInvalid, "DAV-Konfiguration fehlt"))?;
    build_plan(
        scan,
        config.source.clone(),
        &config.include,
        &config.exclude,
        &dav.calendar_url,
        &dav.contacts_url,
        None,
    )
}

pub fn folder_selected(path: &str, include: &[String], exclude: &[String]) -> bool {
    let excluded = exclude
        .iter()
        .any(|p| path == p || path.starts_with(&format!("{p}/")));
    if excluded {
        return false;
    }
    if include.is_empty() {
        return !is_system_path(path);
    }
    include
        .iter()
        .any(|p| path == p || path.starts_with(&format!("{p}/")))
}

pub fn is_system_path(path: &str) -> bool {
    let last = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    matches!(
        last.as_str(),
        "sync issues"
            | "synchronisierungsprobleme"
            | "search"
            | "suchordner"
            | "aufgaben"
            | "tasks"
            | "notizen"
            | "notes"
    )
}

/// Map a PST folder path to an IMAP mailbox.
///
/// Dovecot in mailcow uses `.` as hierarchy separator; the well-known German
/// and English root names are mapped to their special-use equivalents.
pub fn map_mail_folder(path: &str) -> String {
    let mut parts = path.split('/');
    let first = parts.next().unwrap_or(path);
    let rest: Vec<&str> = parts.collect();
    let mapped = match first.to_lowercase().as_str() {
        "posteingang" | "inbox" => "INBOX",
        "gesendete elemente" | "sent items" | "sent" => "Sent",
        "entwürfe" | "entwurfe" | "drafts" => "Drafts",
        "gelöschte elemente" | "geloschte elemente" | "deleted items" | "trash" => "Trash",
        "junk-e-mail" | "junk email" | "junk" | "spam" => "Junk",
        "archiv" | "archive" => "Archives",
        _ => first,
    };
    let mut out = mapped.to_string();
    for part in rest {
        if part.is_empty() {
            continue;
        }
        out.push('.');
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, ScanResult, SourceItem};

    fn item(path: &str, kind: ItemKind) -> SourceItem {
        SourceItem {
            source_id: format!("id-{path}-{}", kind.as_str()),
            entry_id: Vec::new(),
            node_id: 1,
            folder_path: path.to_string(),
            item_kind: kind,
            message_class: match kind {
                ItemKind::Mail => "IPM.Note",
                ItemKind::Appointment => "IPM.Appointment",
                ItemKind::Contact => "IPM.Contact",
                _ => "IPM.Note",
            }
            .to_string(),
            subject: "Test".to_string(),
            size_bytes: 10,
            timestamp: Some(0),
            unread: false,
        }
    }

    #[test]
    fn maps_known_roots_to_special_use() {
        assert_eq!(map_mail_folder("Posteingang"), "INBOX");
        assert_eq!(map_mail_folder("Posteingang/Projekte"), "INBOX.Projekte");
        assert_eq!(map_mail_folder("Gesendete Elemente"), "Sent");
        assert_eq!(map_mail_folder("Gelöschte Elemente"), "Trash");
        assert_eq!(map_mail_folder("Archiv/2024"), "Archives.2024");
        assert_eq!(map_mail_folder("Kunden/Acme"), "Kunden.Acme");
    }

    #[test]
    fn selection_respects_include_and_exclude() {
        assert!(folder_selected("Kunden/Acme", &[], &[]));
        assert!(!folder_selected("Sync Issues", &[], &[]));
        assert!(folder_selected("Kunden/Acme", &["Kunden".into()], &[]));
        assert!(!folder_selected("Kunden/Acme", &[], &["Kunden".into()]));
    }

    #[test]
    fn builds_targets_by_item_kind() {
        let scan = ScanResult {
            items: vec![
                item("Posteingang", ItemKind::Mail),
                item("Kalender", ItemKind::Appointment),
                item("Kontakte", ItemKind::Contact),
            ],
            ..Default::default()
        };
        let plan = build_plan(
            &scan,
            "test.pst".into(),
            &[],
            &[],
            "https://example.de/SOGo/dav/u/Calendar/personal/",
            "https://example.de/SOGo/dav/u/Contacts/personal/",
            None,
        )
        .unwrap();
        assert_eq!(plan.items.len(), 3);
        assert!(matches!(&plan.items[0].target, TargetRef::ImapFolder(v) if v == "INBOX"));
        assert!(matches!(&plan.items[1].target, TargetRef::CalDav(_)));
        assert!(matches!(&plan.items[2].target, TargetRef::CardDav(_)));
    }
}

pub fn selected_folder_paths(
    folders: &[ScannedFolder],
    include: &[String],
    exclude: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(folder: &ScannedFolder, out: &mut Vec<String>, include: &[String], exclude: &[String]) {
        if folder_selected(&folder.path, include, exclude) {
            out.push(folder.path.clone());
        }
        for child in &folder.children {
            walk(child, out, include, exclude);
        }
    }
    for folder in folders {
        walk(folder, &mut out, include, exclude);
    }
    out
}
