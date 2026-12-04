//! Resumable migration engine. Rendering and target I/O are traits so the
//! engine stays headless and testable.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::domain::{
    AppendResult, DavResult, ItemKind, MapiItem, MigrationPlan, PlannedItem, ProgressEvent,
    Rendered, ScanResult, SourceItem, TargetRef,
};
use crate::error::{Error, ErrorCode, Result};
use crate::journal::{DeliveryRecord, ItemState, Journal};

/// Reads a full item from the source archive.
pub trait ItemSource {
    fn read_item(&self, item: &SourceItem) -> Result<MapiItem>;
}

/// Renders one item into its target representation.
pub trait Renderer {
    fn render(&self, item: &MapiItem, kind: ItemKind) -> Result<Rendered>;
}

/// Mail target (IMAP).
pub trait MailSink {
    fn ensure_folder(&mut self, folder: &str) -> Result<()>;
    fn append(
        &mut self,
        folder: &str,
        bytes: &[u8],
        flags: &[String],
        internal_date: Option<i64>,
    ) -> Result<AppendResult>;
    /// Verify one appended message. Returning `Ok(true)` means verified.
    fn verify(&mut self, _folder: &str, _uid: u32, _expected_hash: &str) -> Result<bool> {
        Ok(false)
    }
}

/// Calendar/contact target (CalDAV/CardDAV).
pub trait DavSink {
    fn ensure_collection(&mut self, collection_url: &str) -> Result<()>;
    fn put(
        &mut self,
        collection_url: &str,
        resource_name: &str,
        body: &[u8],
        content_type: &str,
    ) -> Result<DavResult>;
}

enum DeliveryOutcome {
    Imap(AppendResult),
    Dav,
}

#[derive(Debug, Default, Clone)]
pub struct RunOutcome {
    pub written: usize,
    pub verified: usize,
    pub skipped: usize,
    pub failed: usize,
    pub bytes: u64,
    pub warnings: Vec<String>,
}

pub struct Engine<'a> {
    pub plan: &'a MigrationPlan,
    pub journal: Journal,
    pub source: &'a dyn ItemSource,
    pub renderer: &'a dyn Renderer,
    pub mail: &'a mut dyn MailSink,
    pub dav: &'a mut dyn DavSink,
    pub verify_percent: u8,
    pub stop_on_error: bool,
}

impl<'a> Engine<'a> {
    pub fn run(&mut self, progress: &mut dyn FnMut(ProgressEvent)) -> Result<RunOutcome> {
        let mut outcome = RunOutcome::default();
        let grouped = group_by_target(&self.plan.items);
        let total = self.plan.items.len();
        let mut processed = 0usize;

        for (target, items) in grouped {
            let total_in_folder = items.len();
            let mut done = 0usize;
            let mut failed = 0usize;
            progress(ProgressEvent::FolderStarted {
                target: target.as_str().to_string(),
                total: total_in_folder,
            });

            match &target {
                TargetRef::ImapFolder(folder) => {
                    if let Err(e) = self.mail.ensure_folder(folder) {
                        self.fail_all(&items, &e)?;
                        outcome.failed += items.len();
                        if self.stop_on_error || e.code.is_stop() {
                            return Err(e);
                        }
                        continue;
                    }
                }
                TargetRef::CalDav(url) | TargetRef::CardDav(url) => {
                    if let Err(e) = self.dav.ensure_collection(url) {
                        self.fail_all(&items, &e)?;
                        outcome.failed += items.len();
                        if self.stop_on_error || e.code.is_stop() {
                            return Err(e);
                        }
                        continue;
                    }
                }
            }

            for item in items {
                processed += 1;
                let _ = total;
                match self.journal.state_of(&item.source.source_id) {
                    Ok(Some(ItemState::Verified)) | Ok(Some(ItemState::Done)) => {
                        outcome.skipped += 1;
                        done += 1;
                        progress(ProgressEvent::ItemDone {
                            source_id: item.source.source_id.clone(),
                            target: target.as_str().to_string(),
                            state: "skipped",
                        });
                        continue;
                    }
                    Ok(Some(ItemState::Skipped)) => {
                        outcome.skipped += 1;
                        done += 1;
                        continue;
                    }
                    Ok(_) => {}
                    Err(e) => return Err(e),
                }

                let mapi = match self.source.read_item(&item.source) {
                    Ok(v) => v,
                    Err(e) => {
                        self.record_failure(&item.source.source_id, &e)?;
                        outcome.failed += 1;
                        failed += 1;
                        if self.stop_on_error || e.code.is_stop() {
                            return Err(e);
                        }
                        continue;
                    }
                };

                let rendered = match self.renderer.render(&mapi, item.source.item_kind) {
                    Ok(v) => v,
                    Err(e) => {
                        self.record_failure(&item.source.source_id, &e)?;
                        outcome.failed += 1;
                        failed += 1;
                        if self.stop_on_error || e.code.is_stop() {
                            return Err(e);
                        }
                        continue;
                    }
                };

                if rendered.fidelity == crate::domain::Fidelity::Unsupported {
                    self.journal.set_state(
                        &item.source.source_id,
                        ItemState::Skipped,
                        Some("RENDER-UNSUPPORTED"),
                        rendered.warnings.first().map(String::as_str),
                    )?;
                    outcome.skipped += 1;
                    outcome.warnings.extend(rendered.warnings);
                    continue;
                }
                outcome.warnings.extend(rendered.warnings.clone());

                let hash = sha256_hex(&rendered.bytes);
                let result: Result<DeliveryOutcome> = match &item.target {
                    TargetRef::ImapFolder(folder) => {
                        let flags = imap_flags(&mapi);
                        let date = internal_date(&mapi);
                        self.mail
                            .append(folder, &rendered.bytes, &flags, date)
                            .and_then(|append| {
                                self.journal.record_delivery(
                                    &item.source.source_id,
                                    &DeliveryRecord {
                                        target: folder.clone(),
                                        uid_validity: append.uid_validity,
                                        uid: append.uid,
                                        etag: None,
                                        content_sha256: Some(hash.clone()),
                                        verified: false,
                                    },
                                )?;
                                Ok(DeliveryOutcome::Imap(append))
                            })
                    }
                    TargetRef::CalDav(url) | TargetRef::CardDav(url) => {
                        let resource = rendered.resource_name.clone().ok_or_else(|| {
                            Error::new(
                                ErrorCode::EngUnexpectedState,
                                "DAV-Rendering ohne Ressourcennamen",
                            )
                        })?;
                        self.dav
                            .put(url, &resource, &rendered.bytes, &rendered.content_type)
                            .and_then(|put| {
                                self.journal.record_delivery(
                                    &item.source.source_id,
                                    &DeliveryRecord {
                                        target: url.clone(),
                                        uid_validity: None,
                                        uid: None,
                                        etag: put.etag.clone(),
                                        content_sha256: Some(hash.clone()),
                                        verified: false,
                                    },
                                )?;
                                let _ = put;
                                Ok(DeliveryOutcome::Dav)
                            })
                    }
                };

                match result {
                    Ok(delivery) => {
                        outcome.written += 1;
                        outcome.bytes += rendered.bytes.len() as u64;
                        done += 1;
                        let mut verified = false;
                        if let (TargetRef::ImapFolder(folder), DeliveryOutcome::Imap(append)) =
                            (&item.target, &delivery)
                        {
                            if let Some(uid) = append.uid {
                                if should_verify(self.verify_percent, processed) {
                                    match self.mail.verify(folder, uid, &hash) {
                                        Ok(true) => {
                                            verified = true;
                                            self.journal.record_delivery(
                                                &item.source.source_id,
                                                &DeliveryRecord {
                                                    target: folder.clone(),
                                                    uid_validity: append.uid_validity,
                                                    uid: Some(uid),
                                                    etag: None,
                                                    content_sha256: Some(hash.clone()),
                                                    verified: true,
                                                },
                                            )?;
                                            outcome.verified += 1;
                                        }
                                        Ok(false) => {}
                                        Err(e) => {
                                            outcome.warnings.push(format!(
                                                "Verifikation {}: {}",
                                                item.source.source_id, e
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                        progress(ProgressEvent::ItemDone {
                            source_id: item.source.source_id.clone(),
                            target: target.as_str().to_string(),
                            state: if verified { "verified" } else { "done" },
                        });
                    }
                    Err(e) => {
                        self.record_failure(&item.source.source_id, &e)?;
                        outcome.failed += 1;
                        failed += 1;
                        if self.stop_on_error || e.code.is_stop() {
                            return Err(e);
                        }
                    }
                }
            }

            progress(ProgressEvent::FolderFinished {
                target: target.as_str().to_string(),
                done,
                failed,
            });
        }

        Ok(outcome)
    }

    fn fail_all(&self, items: &[PlannedItem], error: &Error) -> Result<()> {
        for item in items {
            self.record_failure(&item.source.source_id, error)?;
        }
        Ok(())
    }

    fn record_failure(&self, source_id: &str, error: &Error) -> Result<()> {
        self.journal.set_state(
            source_id,
            ItemState::Failed,
            Some(error.code.as_str()),
            Some(&error.message),
        )
    }
}

/// Runs one planned migration through the journal and the supplied targets.
///
/// GUI, CLI and the end-to-end tests share this orchestration so journal import,
/// engine construction and finish-on-success cannot drift between them.
pub fn run_migration(
    plan: &MigrationPlan,
    scan: &ScanResult,
    journal: &Journal,
    source: &dyn ItemSource,
    renderer: &dyn Renderer,
    mail: &mut dyn MailSink,
    dav: &mut dyn DavSink,
    verify_percent: u8,
    finish_on_success: bool,
    progress: &mut dyn FnMut(ProgressEvent),
) -> Result<RunOutcome> {
    let pairs: Vec<_> = plan
        .items
        .iter()
        .map(|item| (item.source.clone(), item.target.clone()))
        .collect();
    journal.import_scan(scan, &pairs)?;
    journal.integrity_check()?;

    let mut engine = Engine {
        plan,
        journal: journal.clone(),
        source,
        renderer,
        mail,
        dav,
        verify_percent,
        stop_on_error: false,
    };
    let outcome = engine.run(progress)?;
    // Keep the run open after failures so the next start resumes it and retries
    // only the failed/pending items instead of duplicating successes. A CLI run
    // stopped by --limit also stays open.
    if outcome.failed == 0 && finish_on_success {
        journal.finish()?;
    }
    Ok(outcome)
}

fn group_by_target(items: &[PlannedItem]) -> BTreeMap<TargetRef, Vec<PlannedItem>> {
    let mut map: BTreeMap<TargetRef, Vec<PlannedItem>> = BTreeMap::new();
    for item in items {
        map.entry(item.target.clone())
            .or_default()
            .push(item.clone());
    }
    map
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Map MAPI flags to IMAP flags. Never emits `\Deleted`.
pub fn imap_flags(item: &MapiItem) -> Vec<String> {
    let mut flags = Vec::new();
    let mf = item.message_flags();
    if mf & 0x0000_0001 != 0 {
        flags.push("\\Seen".to_string());
    }
    if mf & 0x0000_0008 != 0 {
        flags.push("\\Draft".to_string());
    }
    if item
        .i32(0x1081)
        .map(|verb| verb == 102 || verb == 103)
        .unwrap_or(false)
    {
        flags.push("\\Answered".to_string());
    }
    if item.bool(0x1095).unwrap_or(false) || item.string(0x8015).is_some() {
        flags.push("\\Flagged".to_string());
    }
    for category in item.categories().into_iter().take(10) {
        let cleaned: String = category
            .chars()
            .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\')
            .take(64)
            .collect();
        if !cleaned.is_empty() {
            flags.push(cleaned);
        }
    }
    flags
}

pub fn internal_date(item: &MapiItem) -> Option<i64> {
    item.time(0x0E06)
        .or_else(|| item.time(0x0039))
        .or_else(|| item.time(0x3007))
}

fn should_verify(percent: u8, index: usize) -> bool {
    if percent == 0 {
        return false;
    }
    if percent >= 100 {
        return true;
    }
    index % (100 / percent.max(1) as usize).max(1) == 0
}

/// Compute the stable plan hash from selected source ids and targets.
pub fn plan_hash(items: &[(SourceItem, TargetRef)]) -> String {
    let mut hasher = Sha256::new();
    for (item, target) in items {
        hasher.update(item.source_id.as_bytes());
        hasher.update(b"\0");
        hasher.update(target.kind().as_bytes());
        hasher.update(b"\0");
        hasher.update(target.as_str().as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Fidelity, MapiItem, MigrationPlan, PlannedItem, ProgressEvent, Rendered};
    use crate::journal::ItemState;
    use std::path::PathBuf;

    struct MockSource;

    impl ItemSource for MockSource {
        fn read_item(&self, item: &SourceItem) -> Result<MapiItem> {
            if item.source_id == "bad" {
                Err(Error::new(
                    ErrorCode::PstItemUnreadable,
                    "Ordner · Betreff: BTENTRY not found",
                ))
            } else {
                Ok(MapiItem::default())
            }
        }
    }

    struct MockRenderer;

    impl Renderer for MockRenderer {
        fn render(&self, _item: &MapiItem, _kind: ItemKind) -> Result<Rendered> {
            Ok(Rendered {
                bytes: b"message".to_vec(),
                content_type: "message/rfc822".to_string(),
                fidelity: Fidelity::Exact,
                warnings: Vec::new(),
                resource_name: None,
            })
        }
    }

    #[derive(Default)]
    struct MockMail {
        appends: usize,
    }

    impl MailSink for MockMail {
        fn ensure_folder(&mut self, _folder: &str) -> Result<()> {
            Ok(())
        }

        fn append(
            &mut self,
            _folder: &str,
            bytes: &[u8],
            _flags: &[String],
            _internal_date: Option<i64>,
        ) -> Result<AppendResult> {
            self.appends += 1;
            Ok(AppendResult {
                uid_validity: Some(1),
                uid: Some(self.appends as u32),
                bytes: bytes.len() as u64,
            })
        }
    }

    struct MockDav;

    impl DavSink for MockDav {
        fn ensure_collection(&mut self, _url: &str) -> Result<()> {
            Ok(())
        }

        fn put(
            &mut self,
            _url: &str,
            _name: &str,
            _body: &[u8],
            _content_type: &str,
        ) -> Result<DavResult> {
            Err(Error::new(
                ErrorCode::EngUnexpectedState,
                "DAV im Mail-Test",
            ))
        }
    }

    fn source_item(id: &str) -> SourceItem {
        SourceItem {
            source_id: id.to_string(),
            entry_id: Vec::new(),
            node_id: 1,
            folder_path: "Posteingang".to_string(),
            item_kind: ItemKind::Mail,
            message_class: "IPM.Note".to_string(),
            subject: id.to_string(),
            size_bytes: 1,
            timestamp: None,
            unread: false,
        }
    }

    #[test]
    fn unreadable_item_does_not_abort_the_run() {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = Journal::open(
            &dir.path().join("journal.sqlite3"),
            "test.pst",
            "hash",
            "target",
        )
        .expect("journal");
        let plan = MigrationPlan {
            source_path: PathBuf::from("test.pst"),
            plan_hash: "hash".to_string(),
            folders: Vec::new(),
            items: ["bad", "good"]
                .into_iter()
                .map(|id| PlannedItem {
                    source: source_item(id),
                    target: TargetRef::ImapFolder("INBOX".to_string()),
                })
                .collect(),
        };
        let mut mail = MockMail::default();
        let mut dav = MockDav;
        let mut progress = |_event: ProgressEvent| {};

        let outcome = run_migration(
            &plan,
            &ScanResult::default(),
            &journal,
            &MockSource,
            &MockRenderer,
            &mut mail,
            &mut dav,
            0,
            true,
            &mut progress,
        )
        .expect("Lauf darf nicht am Einzelelement scheitern");

        assert_eq!(outcome.failed, 1);
        assert_eq!(outcome.written, 1);
        assert_eq!(mail.appends, 1);
        assert_eq!(
            journal.state_of("bad").expect("state"),
            Some(ItemState::Failed)
        );
        assert_eq!(
            journal.state_of("good").expect("state"),
            Some(ItemState::Done)
        );
    }
}
