//! Headless CLI: scan, plan, run and verify a PST migration.

use std::io::Write as _;
use std::path::Path;

use p2m_core::config::{AppPaths, RunConfig};
use p2m_core::domain::{ProgressEvent, ScannedFolder, SourceItem, TargetRef};
use p2m_core::engine::{DavSink, Engine, ItemSource, MailSink, Renderer, RunOutcome, plan_hash};
use p2m_core::error::{Error, ErrorCode, Result};
use p2m_core::journal::Journal;
use p2m_core::plan::{build_from_config, selected_folder_paths};
use p2m_formats::StandardRenderer;
use p2m_pst::reader::PstReader;
use p2m_targets::dav::DavTarget;
use p2m_targets::imap::ImapTarget;
use sha2::{Digest, Sha256};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_help();
        return;
    }
    if args[0] == "--version" || args[0] == "-V" {
        println!("p2m {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let result = match args[0].as_str() {
        "scan" => cmd_scan(&args[1..]),
        "plan" => cmd_plan(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "verify" => cmd_verify(&args[1..]),
        other => Err(Error::new(
            ErrorCode::ConfigInvalid,
            format!("Unbekannter Befehl: {other}"),
        )),
    };
    if let Err(error) = result {
        eprintln!("Fehler {}: {}", error.code.as_str(), error.message);
        if let Some(detail) = error.detail {
            eprintln!("Details: {detail}");
        }
        std::process::exit(1);
    }
}

fn print_help() {
    println!(
        "p2m {}\n\n\
         Aufruf:\n  \
                   p2m scan <datei.pst> [--json] [--render]\n  \
          p2m plan --config <config.json>\n  \
          p2m run  --config <config.json> --yes [--limit N]\n  \
          p2m verify --config <config.json>\n\n\
         Die Konfiguration enthält Quellpfad, IMAP- und DAV-Zugangsdaten sowie\n\
         die ausgewählten Ordner. Zugangsdaten werden nie protokolliert.",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_scan(args: &[String]) -> Result<()> {
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .ok_or_else(|| Error::new(ErrorCode::ConfigInvalid, "PST-Pfad fehlt"))?;
    let json = args.iter().any(|a| a == "--json");
    let render = args.iter().any(|a| a == "--render");
    let reader = PstReader::open(path)?;
    let scan = reader.scan()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&scan)
                .map_err(|e| Error::new(ErrorCode::IoLog, e.to_string()))?
        );
        return Ok(());
    }
    println!("Quelle: {}", scan.store_name);
    println!("Datei:  {}", path);
    println!(
        "Größe:  {} | Ordner: {} | Elemente: {}",
        format_bytes(scan.file_size),
        count_folders(&scan.folders),
        scan.items.len()
    );
    println!();
    for folder in &scan.folders {
        print_folder(folder, 0);
    }
    if render {
        println!("\nRender-Prüfung:");
        let renderer = StandardRenderer;
        for item in &scan.items {
            match reader.read_item(item) {
                Ok(mapi) => match renderer.render(&mapi, item.item_kind) {
                    Ok(rendered) => {
                        println!(
                            "  {} [{}] {} → {} B, {}, {} Warnung(en)",
                            item.folder_path,
                            item.item_kind.as_str(),
                            item.subject,
                            rendered.bytes.len(),
                            rendered.fidelity.as_str(),
                            rendered.warnings.len()
                        );
                        for warning in &rendered.warnings {
                            println!("      - {warning}");
                        }
                    }
                    Err(e) => println!(
                        "  {} [{}] {} → Renderer-Fehler {}: {}",
                        item.folder_path,
                        item.item_kind.as_str(),
                        item.subject,
                        e.code.as_str(),
                        e.message
                    ),
                },
                Err(e) => println!(
                    "  {} [{}] {} → Lesefehler {}: {}",
                    item.folder_path,
                    item.item_kind.as_str(),
                    item.subject,
                    e.code.as_str(),
                    e.message
                ),
            }
        }
    }
    if !scan.warnings.is_empty() {
        println!("\nHinweise:");
        for warning in &scan.warnings {
            println!("  - {warning}");
        }
    }
    Ok(())
}

fn print_folder(folder: &ScannedFolder, depth: usize) {
    println!(
        "{:indent$}{} [{}] — {} Elemente, {}",
        "",
        folder.name,
        folder.kind_name(),
        folder.item_count,
        format_bytes(folder.byte_size),
        indent = depth * 2
    );
    for child in &folder.children {
        print_folder(child, depth + 1);
    }
}

fn cmd_plan(args: &[String]) -> Result<()> {
    let config_path = value_of(args, "--config")
        .ok_or_else(|| Error::new(ErrorCode::ConfigInvalid, "--config fehlt"))?;
    let config = RunConfig::load(Path::new(&config_path))?;
    let reader = PstReader::open(&config.source)?;
    let scan = reader.scan()?;
    let plan = build_from_config(&scan, &config)?;
    let (mail, cal, contacts) = plan.counts();
    println!("Quelle:     {}", config.source.display());
    println!("Ziel:       {}", target_summary(&config));
    println!(
        "Plan:       {} Elemente ({} E-Mail, {} Termine, {} Kontakte), {}",
        plan.items.len(),
        mail,
        cal,
        contacts,
        format_bytes(plan.total_bytes())
    );
    println!("Plan-Hash:  {}", plan.plan_hash);
    println!("\nOrdner:");
    for folder in selected_folder_paths(&plan.folders, &config.include, &config.exclude) {
        let count = plan
            .items
            .iter()
            .filter(|i| i.source.folder_path == folder)
            .count();
        if count > 0 {
            println!("  {folder}: {count}");
        }
    }
    println!("\nZum Start: p2m run --config {} --yes", config_path);
    Ok(())
}

fn cmd_run(args: &[String]) -> Result<()> {
    let config_path = value_of(args, "--config")
        .ok_or_else(|| Error::new(ErrorCode::ConfigInvalid, "--config fehlt"))?;
    let config = RunConfig::load(Path::new(&config_path))?;
    let confirmed = args.iter().any(|a| a == "--yes");
    let limit = value_of(args, "--limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(usize::MAX);

    let reader = PstReader::open(&config.source)?;
    let scan = reader.scan()?;
    let mut plan = build_from_config(&scan, &config)?;
    if plan.items.len() > limit {
        plan.items.truncate(limit);
        plan.plan_hash = plan_hash(
            &plan
                .items
                .iter()
                .map(|i| (i.source.clone(), i.target.clone()))
                .collect::<Vec<_>>(),
        );
    }
    let (mail, cal, contacts) = plan.counts();
    println!(
        "Plan: {} Elemente ({} E-Mail, {} Termine, {} Kontakte), {}",
        plan.items.len(),
        mail,
        cal,
        contacts,
        format_bytes(plan.total_bytes())
    );
    if !confirmed {
        println!("\nTrockenlauf. Es wurde nichts geschrieben.");
        println!("Zum Schreiben: p2m run --config {config_path} --yes");
        return Ok(());
    }

    let paths = AppPaths::resolve(
        std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(Path::parent),
    )?;
    let source_hash = hash_source(&config.source)?;
    let journal = Journal::open_or_resume(
        &paths.journal,
        &config.source.to_string_lossy(),
        &source_hash,
        &config.target_key(),
    )?;
    let pairs: Vec<(SourceItem, TargetRef)> = plan
        .items
        .iter()
        .map(|i| (i.source.clone(), i.target.clone()))
        .collect();
    journal.import_scan(&scan, &pairs)?;
    journal.integrity_check()?;

    let imap_config = config.imap.clone();
    let dav_config = config.dav.clone();
    let mut imap = match &imap_config {
        Some(cfg) => Some(ImapTarget::connect(
            &cfg.host,
            cfg.port,
            cfg.tls,
            &cfg.user,
            &cfg.password,
        )?),
        None => None,
    };
    let mut dav = dav_config
        .as_ref()
        .map(|cfg| DavTarget::new(&cfg.user, &cfg.password));
    let mut null_mail = NullMail;
    let mut null_dav = NullDav;
    let mail_sink: &mut dyn MailSink = match imap.as_mut() {
        Some(v) => v,
        None => &mut null_mail,
    };
    let dav_sink: &mut dyn DavSink = match dav.as_mut() {
        Some(v) => v,
        None => &mut null_dav,
    };

    let mut last_report = 0usize;
    let mut progress = |event: ProgressEvent| match event {
        ProgressEvent::FolderStarted { target, total } => {
            println!("\n→ {target} ({total} Elemente)");
            let _ = std::io::stdout().flush();
        }
        ProgressEvent::ItemDone { state, .. } => {
            last_report += 1;
            if last_report % 100 == 0 {
                print!(".");
                let _ = std::io::stdout().flush();
            }
            let _ = state;
        }
        ProgressEvent::Warning { message, .. } => eprintln!("  ! {message}"),
        ProgressEvent::FolderFinished { done, failed, .. } => {
            println!("\n  fertig: {done}, Fehler: {failed}");
        }
    };

    let mut engine = Engine {
        plan: &plan,
        journal: journal.clone(),
        source: &reader as &dyn ItemSource,
        renderer: &StandardRenderer,
        mail: mail_sink,
        dav: dav_sink,
        verify_percent: config.verify_percent.min(100),
        stop_on_error: false,
    };
    let outcome = engine.run(&mut progress)?;
    // A failed or deliberately limited run stays open. Resuming then skips
    // delivered items and retries only what is still pending or failed.
    if outcome.failed == 0 && limit == usize::MAX {
        journal.finish()?;
    }
    print_outcome(&outcome);
    let summary = journal.summary()?;
    println!(
        "\nJournal: {} gesamt, {} offen, {} geschrieben, {} verifiziert, {} übersprungen, {} Fehler",
        summary.total,
        summary.pending,
        summary.done,
        summary.verified,
        summary.skipped,
        summary.failed
    );
    for (source, code, detail) in journal.failures()? {
        eprintln!("  {source}: {code} {detail}");
    }
    Ok(())
}

fn cmd_verify(args: &[String]) -> Result<()> {
    let config_path = value_of(args, "--config")
        .ok_or_else(|| Error::new(ErrorCode::ConfigInvalid, "--config fehlt"))?;
    let config = RunConfig::load(Path::new(&config_path))?;
    let paths = AppPaths::resolve(
        std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(Path::parent),
    )?;
    let journal = Journal::latest(&paths.journal, &config.source.to_string_lossy())?
        .ok_or_else(|| Error::new(ErrorCode::EngJournal, "Kein Journal für diese Quelle"))?;
    journal.integrity_check()?;
    let summary = journal.summary()?;
    println!(
        "Journal-Lauf {}: {} gesamt, {} offen, {} geschrieben, {} verifiziert, {} übersprungen, {} Fehler",
        journal.run_id,
        summary.total,
        summary.pending,
        summary.done,
        summary.verified,
        summary.skipped,
        summary.failed
    );
    for (source, code, detail) in journal.failures()? {
        println!("  {source}: {code} {detail}");
    }
    println!(
        "\nHinweis: Die inhaltliche Prüfung gegen IMAP/DAV erfordert den Zielserver; \
         dieses Kommando prüft Journal-Integrität und Zustände."
    );
    Ok(())
}

fn print_outcome(outcome: &RunOutcome) {
    println!(
        "\nErgebnis: {} geschrieben, {} verifiziert, {} übersprungen, {} Fehler, {}",
        outcome.written,
        outcome.verified,
        outcome.skipped,
        outcome.failed,
        format_bytes(outcome.bytes)
    );
    if !outcome.warnings.is_empty() {
        println!("Hinweise ({}):", outcome.warnings.len());
        for warning in outcome.warnings.iter().take(50) {
            println!("  - {warning}");
        }
        if outcome.warnings.len() > 50 {
            println!("  … {} weitere", outcome.warnings.len() - 50);
        }
    }
}

fn count_folders(folders: &[ScannedFolder]) -> usize {
    folders.iter().map(|f| 1 + count_folders(&f.children)).sum()
}

fn hash_source(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let read = file.read(&mut buffer)?;
    hasher.update(&buffer[..read]);
    let meta = file.metadata()?;
    hasher.update(meta.len().to_le_bytes());
    if let Ok(modified) = meta.modified() {
        if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
            hasher.update(duration.as_secs().to_le_bytes());
        }
    }
    Ok(hex::encode(hasher.finalize()))
}

fn target_summary(config: &RunConfig) -> String {
    let imap = config
        .imap
        .as_ref()
        .map(|c| format!("imap://{}:{} ({})", c.host, c.port, c.user))
        .unwrap_or_else(|| "IMAP nicht konfiguriert".to_string());
    let dav = config
        .dav
        .as_ref()
        .map(|c| c.calendar_url.clone())
        .unwrap_or_else(|| "DAV nicht konfiguriert".to_string());
    format!("{imap} | {dav}")
}

fn value_of(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

struct NullMail;

impl MailSink for NullMail {
    fn ensure_folder(&mut self, folder: &str) -> Result<()> {
        Err(Error::new(
            ErrorCode::TargetInvalid,
            format!("IMAP nicht konfiguriert (Ziel {folder})"),
        ))
    }

    fn append(
        &mut self,
        _folder: &str,
        _bytes: &[u8],
        _flags: &[String],
        _internal_date: Option<i64>,
    ) -> Result<p2m_core::domain::AppendResult> {
        Err(Error::new(
            ErrorCode::TargetInvalid,
            "IMAP nicht konfiguriert",
        ))
    }
}

struct NullDav;

impl DavSink for NullDav {
    fn ensure_collection(&mut self, url: &str) -> Result<()> {
        Err(Error::new(
            ErrorCode::TargetInvalid,
            format!("DAV nicht konfiguriert (Ziel {url})"),
        ))
    }

    fn put(
        &mut self,
        _collection: &str,
        _name: &str,
        _body: &[u8],
        _content_type: &str,
    ) -> Result<p2m_core::domain::DavResult> {
        Err(Error::new(
            ErrorCode::TargetInvalid,
            "DAV nicht konfiguriert",
        ))
    }
}
