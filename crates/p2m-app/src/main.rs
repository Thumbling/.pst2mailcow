//! Portable egui wizard for pst2mailcow.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

mod theme;

use eframe::egui;
use p2m_core::config::{AppPaths, RunConfig};
use p2m_core::domain::{DavConfig, ImapConfig, ProgressEvent, ScanResult, ScannedFolder};
use p2m_core::engine::{RunOutcome, run_migration};
use p2m_core::error::{Error, ErrorCode, Result};
use p2m_core::journal::Journal;
use p2m_core::plan::build_plan;
use p2m_core::sogo;
use p2m_formats::StandardRenderer;
use p2m_pst::reader::PstReader;
use p2m_targets::dav::DavTarget;
use p2m_targets::imap::ImapTarget;
use sha2::{Digest, Sha256};
use theme::{ACCENT, BAD, BG, BORDER, CARD, MUTED, OK, STAT_BG, TEXT, WARN};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1040.0, 760.0])
            .with_min_inner_size([860.0, 620.0])
            .with_title("pst2mailcow"),
        ..Default::default()
    };
    eframe::run_native(
        "pst2mailcow",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Source,
    Folders,
    Target,
    Review,
    Running,
    Report,
}

#[derive(Clone)]
struct SelectNode {
    path: String,
    name: String,
    kind: &'static str,
    item_count: usize,
    byte_size: u64,
    selected: bool,
    children: Vec<SelectNode>,
}

impl SelectNode {
    fn from_folder(folder: &ScannedFolder) -> Self {
        Self {
            path: folder.path.clone(),
            name: folder.name.clone(),
            kind: folder.kind.as_str(),
            item_count: folder.item_count,
            byte_size: folder.byte_size,
            selected: folder.selected,
            children: folder
                .children
                .iter()
                .map(SelectNode::from_folder)
                .collect(),
        }
    }

    fn set_selected(&mut self, value: bool) {
        self.selected = value;
        for child in &mut self.children {
            child.set_selected(value);
        }
    }

    fn selected_paths(&self, out: &mut Vec<String>) {
        if self.selected {
            out.push(self.path.clone());
        }
        for child in &self.children {
            child.selected_paths(out);
        }
    }

    fn selected_count(&self) -> usize {
        let mut count = usize::from(self.selected);
        count += self
            .children
            .iter()
            .map(SelectNode::selected_count)
            .sum::<usize>();
        count
    }
}

#[derive(Clone)]
struct TargetForm {
    host: String,
    port: String,
    tls: bool,
    user: String,
    password: String,
    dav_host: String,
    calendar_url: String,
    contacts_url: String,
    base_auto: bool,
    calendar_auto: bool,
    contacts_auto: bool,
    url_error: Option<String>,
}

impl Default for TargetForm {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: "993".to_string(),
            tls: true,
            user: String::new(),
            password: String::new(),
            dav_host: String::new(),
            calendar_url: String::new(),
            contacts_url: String::new(),
            base_auto: true,
            calendar_auto: true,
            contacts_auto: true,
            url_error: None,
        }
    }
}

impl TargetForm {
    /// Keep the DAV base in sync with the IMAP host and derive both collection
    /// URLs from the base and user. A manually edited base or collection URL
    /// turns the automatic mode off for that field.
    fn prepare_defaults(&mut self) {
        if !self.host.trim().is_empty() && (self.dav_host.trim().is_empty() || self.base_auto) {
            self.dav_host = sogo_base_from_imap_host(&self.host);
            self.base_auto = true;
        }
        if !self.calendar_auto && !self.contacts_auto {
            self.url_error = None;
            return;
        }
        match sogo::personal_collection_urls(&self.dav_host, &self.user) {
            Ok(urls) => {
                if self.calendar_auto {
                    self.calendar_url = urls.calendar;
                }
                if self.contacts_auto {
                    self.contacts_url = urls.contacts;
                }
                self.url_error = None;
            }
            Err(error) => {
                if self.calendar_auto {
                    self.calendar_url.clear();
                }
                if self.contacts_auto {
                    self.contacts_url.clear();
                }
                self.url_error = Some(error.message);
            }
        }
    }

    fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.host.trim().is_empty() {
            errors.push("IMAP-Host fehlt".to_string());
        }
        if self.port.parse::<u16>().map(|p| p == 0).unwrap_or(true) {
            errors.push("IMAP-Port muss zwischen 1 und 65535 liegen".to_string());
        }
        if self.user.trim().is_empty() {
            errors.push("Benutzername fehlt".to_string());
        }
        if self.password.is_empty() {
            errors.push("Passwort fehlt".to_string());
        }
        if self.calendar_url.trim().is_empty() {
            if self.url_error.is_none() || !self.calendar_auto {
                errors.push("Kalender-URL fehlt (SOGo-Basis und Benutzer prüfen)".to_string());
            }
        } else if !self.calendar_url.starts_with("https://") {
            errors.push("Kalender-URL muss mit https:// beginnen".to_string());
        }
        if self.contacts_url.trim().is_empty() {
            if self.url_error.is_none() || !self.contacts_auto {
                errors.push("Kontakt-URL fehlt (SOGo-Basis und Benutzer prüfen)".to_string());
            }
        } else if !self.contacts_url.starts_with("https://") {
            errors.push("Kontakt-URL muss mit https:// beginnen".to_string());
        }
        if let Some(error) = &self.url_error {
            errors.push(format!("SOGo-URLs: {error}"));
        }
        errors
    }

    fn imap(&self) -> ImapConfig {
        ImapConfig {
            host: self.host.trim().to_string(),
            port: self.port.parse().unwrap_or(993),
            user: self.user.trim().to_string(),
            password: self.password.clone(),
            tls: self.tls,
        }
    }

    fn dav(&self) -> DavConfig {
        DavConfig {
            base_url: self.dav_host.trim().trim_end_matches('/').to_string(),
            calendar_url: self.calendar_url.trim().to_string(),
            contacts_url: self.contacts_url.trim().to_string(),
            user: self.user.trim().to_string(),
            password: self.password.clone(),
        }
    }
}

struct RunReport {
    outcome: RunOutcome,
    total: usize,
    pending: usize,
    done: usize,
    verified: usize,
    skipped: usize,
    failed: usize,
    failures: Vec<(String, String, String)>,
    journal_path: PathBuf,
}

enum Msg {
    Progress(ProgressEvent),
    Done(Result<RunReport>),
}

/// Bounds of the interactive elements of the last painted frame. The headless
/// wizard test uses these instead of guessing screen coordinates.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
struct LayoutProbe {
    root: Option<egui::Rect>,
    source_next: Option<egui::Rect>,
    folders_nav: Option<egui::Rect>,
    folders_next: Option<egui::Rect>,
    folders_back: Option<egui::Rect>,
    folders_select_all: Option<egui::Rect>,
    folder_checkbox: Option<egui::Rect>,
    folder_list: Option<egui::Rect>,
    target_nav: Option<egui::Rect>,
    target_plan: Option<egui::Rect>,
    target_back: Option<egui::Rect>,
    imap_card: Option<egui::Rect>,
    dav_card: Option<egui::Rect>,
    target_host: Option<egui::Rect>,
    target_user: Option<egui::Rect>,
    target_base: Option<egui::Rect>,
    target_calendar: Option<egui::Rect>,
    target_contacts: Option<egui::Rect>,
    target_sogo_button: Option<egui::Rect>,
    review_start: Option<egui::Rect>,
    report_new: Option<egui::Rect>,
    report_folders: Option<egui::Rect>,
}

struct App {
    screen: Screen,
    source: Option<PathBuf>,
    scan: Option<ScanResult>,
    scan_error: Option<String>,
    nodes: Vec<SelectNode>,
    target: TargetForm,
    warnings: Vec<String>,
    scan_warnings: Vec<String>,

    plan_total: usize,
    plan_mail: usize,
    plan_cal: usize,
    plan_contacts: usize,
    plan_bytes: u64,

    rx: Option<Receiver<Msg>>,
    running: bool,
    progress_done: usize,
    progress_total: usize,
    current_target: String,
    log: Vec<String>,
    report: Option<RunReport>,
    run_error: Option<String>,
    data_dir: Option<PathBuf>,
    layout: LayoutProbe,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::configure(&cc.egui_ctx);
        let data_dir = AppPaths::resolve(
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(Path::parent),
        )
        .ok()
        .map(|p| p.data_dir);
        Self {
            screen: Screen::Source,
            source: None,
            scan: None,
            scan_error: None,
            nodes: Vec::new(),
            target: TargetForm::default(),
            warnings: Vec::new(),
            scan_warnings: Vec::new(),
            plan_total: 0,
            plan_mail: 0,
            plan_cal: 0,
            plan_contacts: 0,
            plan_bytes: 0,
            rx: None,
            running: false,
            progress_done: 0,
            progress_total: 0,
            current_target: String::new(),
            log: Vec::new(),
            report: None,
            run_error: None,
            data_dir,
            layout: LayoutProbe::default(),
        }
    }

    fn pick_source(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Outlook-Datenbank", &["pst", "ost"])
            .pick_file()
        {
            self.load_source(path);
        }
    }

    fn load_source(&mut self, path: PathBuf) {
        self.source = Some(path.clone());
        self.scan = None;
        self.scan_error = None;
        match PstReader::open(&path).and_then(|reader| reader.scan()) {
            Ok(scan) => {
                self.nodes = scan.folders.iter().map(SelectNode::from_folder).collect();
                self.scan_warnings = scan.warnings.clone();
                self.warnings = scan.warnings.clone();
                self.scan = Some(scan);
            }
            Err(error) => {
                self.scan_warnings.clear();
                self.warnings.clear();
                self.scan_error = Some(format!("{}: {}", error.code.as_str(), error.message));
            }
        }
    }

    fn go_to_folders(&mut self) -> bool {
        if self.scan.is_none() {
            return false;
        }
        self.screen = Screen::Folders;
        true
    }

    fn go_to_target(&mut self) -> bool {
        if self.scan.is_none() {
            return false;
        }
        self.target.prepare_defaults();
        self.recompute_plan();
        self.screen = Screen::Target;
        true
    }

    fn review_plan(&mut self) -> bool {
        self.target.prepare_defaults();
        if !self.target.validate().is_empty() {
            return false;
        }
        self.recompute_plan();
        self.screen = Screen::Review;
        true
    }

    fn selected_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for node in &self.nodes {
            node.selected_paths(&mut out);
        }
        out
    }

    fn recompute_plan(&mut self) {
        self.warnings = self.scan_warnings.clone();
        self.plan_total = 0;
        self.plan_mail = 0;
        self.plan_cal = 0;
        self.plan_contacts = 0;
        self.plan_bytes = 0;
        let (Some(scan), Some(source)) = (&self.scan, &self.source) else {
            return;
        };
        let include = self.selected_paths();
        if include.is_empty() {
            self.warnings.push("Keine Ordner ausgewählt".to_string());
            return;
        }
        match build_plan(
            scan,
            source.clone(),
            &include,
            &[],
            &self.target.calendar_url,
            &self.target.contacts_url,
            None,
        ) {
            Ok(plan) => {
                let (mail, cal, contacts) = plan.counts();
                self.plan_total = plan.items.len();
                self.plan_mail = mail;
                self.plan_cal = cal;
                self.plan_contacts = contacts;
                self.plan_bytes = plan.total_bytes();
            }
            Err(error) => self
                .warnings
                .push(format!("{}: {}", error.code.as_str(), error.message)),
        }
    }

    fn fail_start(&mut self, ctx: &egui::Context, message: String) {
        // Do not let a failed retry show the previous run's success report or
        // progress behind the new error.
        self.rx = None;
        self.running = false;
        self.report = None;
        self.log.clear();
        self.progress_done = 0;
        self.progress_total = 0;
        self.current_target.clear();
        self.run_error = Some(message);
        self.screen = Screen::Report;
        ctx.request_repaint();
    }

    fn start_run(&mut self, ctx: &egui::Context) {
        self.target.prepare_defaults();
        let validation_errors = self.target.validate();
        if !validation_errors.is_empty() {
            self.fail_start(
                ctx,
                format!("Zielkonto unvollständig: {}", validation_errors.join(" · ")),
            );
            return;
        }
        let (Some(scan), Some(source)) = (self.scan.clone(), self.source.clone()) else {
            self.fail_start(ctx, "Keine Quelle geladen".to_string());
            return;
        };
        let include = self.selected_paths();
        let target = self.target.clone();
        let plan = match build_plan(
            &scan,
            source.clone(),
            &include,
            &[],
            &target.calendar_url,
            &target.contacts_url,
            None,
        ) {
            Ok(p) => p,
            Err(error) => {
                self.fail_start(ctx, format!("{}: {}", error.code.as_str(), error.message));
                return;
            }
        };
        if plan.items.is_empty() {
            self.fail_start(ctx, "Der Plan enthält keine Elemente".to_string());
            return;
        }
        let config = RunConfig {
            source: source.clone(),
            imap: Some(target.imap()),
            dav: Some(target.dav()),
            include,
            exclude: Vec::new(),
            dry_run: false,
            verify_percent: 0,
        };
        let data_dir = self
            .data_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("pst2mailcow"));
        let journal_path = data_dir.join("journal.sqlite3");
        let source_hash = hash_source(&source).unwrap_or_else(|_| "unknown".to_string());

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.running = true;
        self.progress_done = 0;
        self.progress_total = plan.items.len();
        self.current_target = "Verbinde …".to_string();
        self.log.clear();
        self.run_error = None;
        self.report = None;
        self.screen = Screen::Running;

        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = run_worker(
                plan,
                config,
                source,
                source_hash,
                journal_path,
                tx.clone(),
                ctx.clone(),
            );
            let _ = tx.send(Msg::Done(result));
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(Msg::Progress(event)) => match event {
                    ProgressEvent::FolderStarted { target, total } => {
                        self.current_target = format!("{target} ({total})");
                        self.log.push(format!("Start: {target} · {total} Elemente"));
                    }
                    ProgressEvent::ItemDone { state, .. } => {
                        self.progress_done += 1;
                        if state == "verified" {
                            self.log.push("Element verifiziert".to_string());
                        }
                    }
                    ProgressEvent::Warning { message, .. } => {
                        self.log.push(format!("Hinweis: {message}"));
                    }
                    ProgressEvent::FolderFinished {
                        target,
                        done,
                        failed,
                    } => {
                        self.log
                            .push(format!("Fertig: {target} · {done} ok, {failed} Fehler"));
                    }
                },
                Ok(Msg::Done(result)) => {
                    self.running = false;
                    match result {
                        Ok(report) => {
                            self.report = Some(report);
                            self.screen = Screen::Report;
                        }
                        Err(error) => {
                            self.run_error =
                                Some(format!("{}: {}", error.code.as_str(), error.message));
                            self.screen = Screen::Report;
                        }
                    }
                    self.rx = None;
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.running = false;
                    self.run_error = Some("Import-Thread wurde beendet".to_string());
                    self.screen = Screen::Report;
                    self.rx = None;
                    return;
                }
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(root);
    }
}

impl App {
    fn draw(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        self.poll();
        if self.running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        if let Some(path) = dropped_pst(&ctx) {
            if self.screen == Screen::Source {
                self.load_source(path);
            }
        }

        egui::Panel::top("header")
            .frame(
                egui::Frame::NONE
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(24, 18)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("pst2mailcow")
                            .size(23.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new("PST → mailcow/SOGo")
                            .size(13.0)
                            .color(MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(14.0);
                steps(ui, self.screen);
            });

        egui::Panel::bottom("footer")
            .frame(
                egui::Frame::NONE
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(24, 12)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    if let Some(dir) = &self.data_dir {
                        ui.label(
                            egui::RichText::new(format!("Daten: {}", dir.display()))
                                .size(11.0)
                                .color(MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.screen != Screen::Running && ui.button("Abbrechen").clicked() {
                            self.screen = Screen::Source;
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(24, 18)),
            )
            .show(root, |ui| self.draw_screen(ui));
    }

    fn draw_screen(&mut self, ui: &mut egui::Ui) {
        match self.screen {
            Screen::Source => self.ui_source(ui),
            Screen::Folders => self.ui_folders(ui),
            Screen::Target => self.ui_target(ui),
            Screen::Review => self.ui_review(ui),
            Screen::Running => self.ui_running(ui),
            Screen::Report => self.ui_report(ui),
        }
    }
}

impl App {
    fn ui_source(&mut self, ui: &mut egui::Ui) {
        self.layout = LayoutProbe {
            root: Some(ui.max_rect()),
            ..Default::default()
        };
        section_title(
            ui,
            "Quelldatei wählen",
            "Outlook-PST oder OST, ausschließlich lesend geöffnet.",
        );
        card(ui, |ui| {
            if let Some(path) = &self.source {
                ui.label(
                    egui::RichText::new(path.file_name().unwrap_or_default().to_string_lossy())
                        .size(18.0)
                        .strong(),
                );
                ui.label(
                    egui::RichText::new(path.display().to_string())
                        .size(12.0)
                        .color(MUTED),
                );
                ui.add_space(8.0);
                if let Some(scan) = &self.scan {
                    ui.horizontal_wrapped(|ui| {
                        stat(ui, "Elemente", &scan.items.len().to_string());
                        stat(ui, "Ordner", &count_folders(&scan.folders).to_string());
                        stat(ui, "Größe", &format_bytes(scan.file_size));
                        stat(ui, "Store", &scan.store_name);
                    });
                }
            } else {
                ui.label(
                    egui::RichText::new("Noch keine Datei ausgewählt.")
                        .size(15.0)
                        .color(MUTED),
                );
                ui.label(
                    egui::RichText::new("Datei hierher ziehen oder unten auswählen.")
                        .size(13.0)
                        .color(MUTED),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("PST/OST auswählen …").clicked() {
                    self.pick_source();
                }
                if self.source.is_some() && ui.button("Neu einlesen").clicked() {
                    if let Some(path) = self.source.clone() {
                        self.load_source(path);
                    }
                }
            });
        });

        if let Some(error) = &self.scan_error {
            ui.add_space(12.0);
            banner(ui, error, BAD);
            if let Some(hint) = error_help(error) {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(hint).size(12.0).color(MUTED));
            }
        }
        if !self.warnings.is_empty() {
            ui.add_space(8.0);
            for warning in &self.warnings {
                ui.label(
                    egui::RichText::new(format!("· {warning}"))
                        .size(12.0)
                        .color(WARN),
                );
            }
        }

        ui.add_space(18.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let next = ui.add_enabled(
                self.scan.is_some(),
                egui::Button::new("Weiter zu den Ordnern  →"),
            );
            self.layout.source_next = Some(next.rect);
            if next.clicked() {
                self.go_to_folders();
            }
        });
    }

    fn ui_folders(&mut self, ui: &mut egui::Ui) {
        self.layout = LayoutProbe {
            root: Some(ui.max_rect()),
            ..Default::default()
        };
        // A fixed bottom bar that does not depend on panel sizing. It stays
        // inside the window even when the folder tree is long.
        let bar_rect = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - 62.0),
            ui.max_rect().right_bottom(),
        );
        section_title(
            ui,
            "Ordner auswählen",
            "Nur markierte Ordner und ihre Unterordner werden importiert.",
        );
        ui.horizontal(|ui| {
            let select_all = ui.button("Alle auswählen");
            self.layout.folders_select_all = Some(select_all.rect);
            if select_all.clicked() {
                for node in &mut self.nodes {
                    node.set_selected(true);
                }
            }
            if ui.button("Keine auswählen").clicked() {
                for node in &mut self.nodes {
                    node.set_selected(false);
                }
            }
            let selected = self
                .nodes
                .iter()
                .map(SelectNode::selected_count)
                .sum::<usize>();
            ui.label(
                egui::RichText::new(format!("{selected} Ordner markiert"))
                    .size(12.0)
                    .color(MUTED),
            );
        });
        ui.add_space(8.0);
        // `card` adds 16 px of margin on each side. Reserve that plus a small
        // gap so the list cannot paint over the fixed navigation bar (the
        // min-height clamp used to make that happen in shorter windows).
        let available_for_list = (bar_rect.top() - ui.cursor().top() - 40.0).max(120.0);
        let list_height = available_for_list.min(430.0);
        let mut first_checkbox = None;
        let list = card(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(list_height)
                .show(ui, |ui| {
                    if self.nodes.is_empty() {
                        ui.label("Keine Ordner gefunden.");
                    }
                    for node in &mut self.nodes {
                        folder_node(ui, node, &mut first_checkbox);
                    }
                });
        });
        self.layout.folder_list = Some(list.response.rect);
        self.layout.folder_checkbox = first_checkbox;

        // Draw and register the navigation after the scrollable list. The list
        // is interactive over its whole surface and can reach into the bottom
        // strip at small window sizes; painting the bar last keeps its buttons
        // both visible and clickable.
        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("folders_nav_bar")
                .max_rect(bar_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        egui::Frame::NONE.show(&mut bar_ui, |ui| {
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let next = ui.button("Weiter zum Ziel  →");
                self.layout.folders_next = Some(next.rect);
                if next.clicked() {
                    self.go_to_target();
                }
                let back = ui.button("← Zurück");
                self.layout.folders_back = Some(back.rect);
                if back.clicked() {
                    self.screen = Screen::Source;
                }
            });
        });
        self.layout.folders_nav = Some(bar_rect);
    }

    fn ui_target(&mut self, ui: &mut egui::Ui) {
        self.layout = LayoutProbe {
            root: Some(ui.max_rect()),
            ..Default::default()
        };
        self.target.prepare_defaults();
        let errors = self.target.validate();
        let nav_height = if errors.is_empty() { 62.0 } else { 108.0 };
        let bar_rect = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - nav_height),
            ui.max_rect().right_bottom(),
        );
        section_title(
            ui,
            "Zielkonto",
            "IMAP für E-Mail, CalDAV/CardDAV für Termine und Kontakte.",
        );
        let form_height = (bar_rect.top() - ui.cursor().top() - 8.0).max(160.0);
        egui::ScrollArea::vertical()
            .max_height(form_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if ui.available_width() >= 900.0 {
                    ui.columns(2, |columns| {
                        self.layout.imap_card = Some(self.imap_card(&mut columns[0]));
                        self.layout.dav_card = Some(self.dav_card(&mut columns[1]));
                    });
                } else {
                    self.layout.imap_card = Some(self.imap_card(ui));
                    ui.add_space(12.0);
                    self.layout.dav_card = Some(self.dav_card(ui));
                }
            });

        // As on the folder screen, create the fixed navigation last so a
        // scroll area cannot cover or steal clicks from the primary action.
        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("target_nav_bar")
                .max_rect(bar_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        egui::Frame::NONE.show(&mut bar_ui, |ui| {
            if !errors.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(errors.join("  ·  "))
                            .size(11.5)
                            .color(WARN),
                    )
                    .wrap(),
                );
            }
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let plan = ui.add_enabled(errors.is_empty(), egui::Button::new("Plan prüfen  →"));
                self.layout.target_plan = Some(plan.rect);
                if plan.clicked() {
                    self.review_plan();
                }
                let back = ui.button("← Zurück");
                self.layout.target_back = Some(back.rect);
                if back.clicked() {
                    self.screen = Screen::Folders;
                }
            });
        });
        self.layout.target_nav = Some(bar_rect);
    }

    fn imap_card(&mut self, ui: &mut egui::Ui) -> egui::Rect {
        let response = card(ui, |ui| {
            ui.label(egui::RichText::new("IMAP").strong().size(15.0));
            ui.add_space(6.0);
            egui::Grid::new("imap_grid")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Host");
                    let host = ui.text_edit_singleline(&mut self.target.host);
                    self.layout.target_host = Some(host.rect);
                    ui.end_row();
                    ui.label("Port");
                    ui.add(egui::TextEdit::singleline(&mut self.target.port).desired_width(90.0));
                    ui.end_row();
                    ui.label("TLS");
                    ui.checkbox(&mut self.target.tls, "Implizites TLS (993)");
                    ui.end_row();
                    ui.label("Benutzer");
                    let user = ui.text_edit_singleline(&mut self.target.user);
                    self.layout.target_user = Some(user.rect);
                    ui.end_row();
                    ui.label("Passwort");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.target.password)
                            .password(true)
                            .desired_width(300.0),
                    );
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Für SOGo ein App-Passwort mit DAV-Zugriff verwenden. Das Passwort bleibt nur im Arbeitsspeicher.",
                )
                .size(11.0)
                .color(MUTED),
            );
        });
        response.response.rect
    }

    fn dav_card(&mut self, ui: &mut egui::Ui) -> egui::Rect {
        let response = card(ui, |ui| {
            ui.label(egui::RichText::new("SOGo / DAV").strong().size(15.0));
            ui.add_space(6.0);
            egui::Grid::new("dav_grid")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label("SOGo-Basis");
                    let base = ui.text_edit_singleline(&mut self.target.dav_host);
                    self.layout.target_base = Some(base.rect);
                    if base.changed() {
                        self.target.base_auto = false;
                    }
                    ui.end_row();
                    ui.label("Kalender-URL");
                    let calendar = ui.add(
                        egui::TextEdit::singleline(&mut self.target.calendar_url)
                            .desired_width(300.0),
                    );
                    self.layout.target_calendar = Some(calendar.rect);
                    if calendar.changed() {
                        self.target.calendar_auto = false;
                    }
                    ui.end_row();
                    ui.label("Kontakt-URL");
                    let contacts = ui.add(
                        egui::TextEdit::singleline(&mut self.target.contacts_url)
                            .desired_width(300.0),
                    );
                    self.layout.target_contacts = Some(contacts.rect);
                    if contacts.changed() {
                        self.target.contacts_auto = false;
                    }
                    ui.end_row();
                });
            ui.add_space(6.0);
            let sogo_button = ui.button("SOGo-URLs neu erzeugen");
            self.layout.target_sogo_button = Some(sogo_button.rect);
            if sogo_button.clicked() {
                self.target.calendar_auto = true;
                self.target.contacts_auto = true;
                self.target.prepare_defaults();
            }
            let auto_state = match (self.target.calendar_auto, self.target.contacts_auto) {
                (true, true) => "Beide URLs folgen automatisch aus SOGo-Basis und Benutzer.",
                (true, false) => {
                    "Kalender-URL folgt automatisch; Kontakt-URL ist manuell überschrieben."
                }
                (false, true) => {
                    "Kontakt-URL folgt automatisch; Kalender-URL ist manuell überschrieben."
                }
                (false, false) => {
                    "Beide URLs sind manuell überschrieben; „SOGo-URLs neu erzeugen“ setzt sie zurück."
                }
            };
            ui.label(egui::RichText::new(auto_state).size(11.0).color(MUTED));
            if let Some(error) = &self.target.url_error {
                ui.label(
                    egui::RichText::new(format!("URL-Ableitung: {error}"))
                        .size(11.0)
                        .color(WARN),
                );
            }
            ui.label(
                egui::RichText::new(
                    "Basis: https://mail.example.de oder https://mail.example.de/SOGo – /SOGo wird nicht doppelt angehängt.",
                )
                .size(11.0)
                .color(MUTED),
            );
        });
        response.response.rect
    }

    fn ui_review(&mut self, ui: &mut egui::Ui) {
        self.layout = LayoutProbe {
            root: Some(ui.max_rect()),
            ..Default::default()
        };
        // Keep the primary action in a fixed footer. With a long warning list
        // or an error banner the old inline button could be pushed below the
        // central panel, making the wizard look stuck at the review step.
        let bar_rect = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - 62.0),
            ui.max_rect().right_bottom(),
        );
        let content_height = (bar_rect.top() - ui.cursor().top() - 8.0).max(120.0);
        egui::ScrollArea::vertical()
            .max_height(content_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                section_title(
                    ui,
                    "Plan prüfen",
                    "Ein letzter Blick, dann startet der Import. Abgebrochene Läufe werden fortgesetzt.",
                );
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        stat(ui, "Gesamt", &self.plan_total.to_string());
                        stat(ui, "E-Mail", &self.plan_mail.to_string());
                        stat(ui, "Termine", &self.plan_cal.to_string());
                        stat(ui, "Kontakte", &self.plan_contacts.to_string());
                        stat(ui, "Daten", &format_bytes(self.plan_bytes));
                    });
                    ui.add_space(8.0);
                    let account = account_label(&self.target.user, &self.target.host);
                    ui.label(
                        egui::RichText::new(format!(
                            "Ziel: {} · {}",
                            account, self.target.calendar_url
                        ))
                        .size(12.0)
                        .color(MUTED),
                    );
                });

                if self.plan_total == 0 {
                    ui.add_space(12.0);
                    banner(ui, "Der Plan ist leer. Bitte Ordner auswählen.", WARN);
                }
                if !self.warnings.is_empty() {
                    ui.add_space(10.0);
                    for warning in self.warnings.iter().take(10) {
                        ui.label(
                            egui::RichText::new(format!("· {warning}"))
                                .size(12.0)
                                .color(WARN),
                        );
                    }
                }

                ui.add_space(14.0);
                card(ui, |ui| {
                    ui.label(egui::RichText::new("Was passiert?").strong());
                    ui.label("• E-Mails werden per IMAP APPEND in die passenden Ordner geschrieben.");
                    ui.label("• Termine werden als iCalendar, Kontakte als vCard 3.0 per HTTPS abgelegt.");
                    ui.label("• Vorhandene Zielobjekte werden nicht überschrieben.");
                    ui.label("• Ein Journal ermöglicht das Fortsetzen nach Abbruch.");
                });

                if let Some(error) = &self.run_error {
                    ui.add_space(10.0);
                    banner(ui, error, BAD);
                }
            });

        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("review_nav_bar")
                .max_rect(bar_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        egui::Frame::NONE.show(&mut bar_ui, |ui| {
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let start = ui.add_enabled(
                    self.plan_total > 0,
                    egui::Button::new(egui::RichText::new("Migration starten").strong()),
                );
                self.layout.review_start = Some(start.rect);
                if start.clicked() {
                    self.start_run(ui.ctx());
                }
                if ui.button("← Zurück").clicked() {
                    self.screen = Screen::Target;
                }
            });
        });
    }

    fn ui_running(&mut self, ui: &mut egui::Ui) {
        section_title(ui, "Import läuft", "Bitte das Fenster geöffnet lassen.");
        let fraction = if self.progress_total == 0 {
            0.0
        } else {
            (self.progress_done as f32 / self.progress_total as f32).clamp(0.0, 1.0)
        };
        card(ui, |ui| {
            ui.label(
                egui::RichText::new(&self.current_target)
                    .size(14.0)
                    .strong(),
            );
            ui.add_space(8.0);
            // Keep the percentage outside the bar. egui paints ProgressBar
            // text over the partially filled accent area with a single colour;
            // that would put either light text on the light accent fill or dark
            // text on the dark unfilled remainder.
            ui.add(
                egui::ProgressBar::new(fraction)
                    .desired_width(ui.available_width())
                    .fill(ACCENT),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!(
                    "{:.0}% · {} von {} Elementen",
                    fraction * 100.0,
                    self.progress_done,
                    self.progress_total
                ))
                .size(12.0)
                .color(MUTED),
            );
        });
        ui.add_space(12.0);
        card(ui, |ui| {
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .max_height(300.0)
                .show(ui, |ui| {
                    for line in self.log.iter().rev().take(40).rev() {
                        ui.label(egui::RichText::new(line).size(11.0).color(MUTED));
                    }
                });
        });
    }

    fn ui_report(&mut self, ui: &mut egui::Ui) {
        self.layout = LayoutProbe {
            root: Some(ui.max_rect()),
            ..Default::default()
        };
        let bar_rect = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - 62.0),
            ui.max_rect().right_bottom(),
        );
        let content_height = (bar_rect.top() - ui.cursor().top() - 8.0).max(120.0);
        egui::ScrollArea::vertical()
            .max_height(content_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                section_title(ui, "Ergebnis", "Zusammenfassung des Laufs.");
                if let Some(error) = &self.run_error {
                    banner(ui, error, BAD);
                    if let Some(hint) = error_help(error) {
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(hint).size(12.0).color(MUTED));
                    }
                    ui.add_space(12.0);
                }
                if let Some(report) = &self.report {
                    card(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            stat(ui, "Geschrieben", &report.outcome.written.to_string());
                            stat(ui, "Verifiziert", &report.outcome.verified.to_string());
                            stat(ui, "Übersprungen", &report.outcome.skipped.to_string());
                            stat(ui, "Fehler", &report.outcome.failed.to_string());
                            stat(ui, "Daten", &format_bytes(report.outcome.bytes));
                        });
                        if report.failed > 0 || report.pending > 0 {
                            ui.add_space(8.0);
                            banner(
                                ui,
                                "Der Lauf bleibt offen. Beim nächsten Start werden nur offene und fehlerhafte Elemente erneut versucht.",
                                WARN,
                            );
                        }
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "Journal: {} gesamt · {} offen · {} geschrieben · {} verifiziert · {} übersprungen · {} Fehler",
                                report.total,
                                report.pending,
                                report.done,
                                report.verified,
                                report.skipped,
                                report.failed
                            ))
                            .size(12.0)
                            .color(MUTED),
                        );
                    });
                    if !report.failures.is_empty() {
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Fehler").strong().color(BAD));
                        egui::ScrollArea::vertical()
                            .max_height(160.0)
                            .show(ui, |ui| {
                                for (source, code, detail) in report.failures.iter().take(100) {
                                    let label = if detail.trim().is_empty() {
                                        source.as_str()
                                    } else {
                                        detail.as_str()
                                    };
                                    ui.label(format!("{label} ({code})"))
                                        .on_hover_text(format!("Quell-ID: {source}"));
                                }
                            });
                    }
                    if !report.outcome.warnings.is_empty() {
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Hinweise").strong().color(WARN));
                        egui::ScrollArea::vertical()
                            .max_height(140.0)
                            .show(ui, |ui| {
                                for warning in report.outcome.warnings.iter().take(100) {
                                    ui.label(egui::RichText::new(warning).size(11.0).color(MUTED));
                                }
                            });
                    }
                    ui.add_space(10.0);
                    if ui.button("Datenordner öffnen").clicked() {
                        open_folder(&report.journal_path);
                    }
                }
            });

        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("report_nav_bar")
                .max_rect(bar_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        egui::Frame::NONE.show(&mut bar_ui, |ui| {
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let new = ui.button("Neue Migration");
                self.layout.report_new = Some(new.rect);
                if new.clicked() {
                    self.screen = Screen::Source;
                    self.report = None;
                    self.run_error = None;
                    self.log.clear();
                    self.progress_done = 0;
                }
                let folders = ui.button("Zur Ordnerauswahl");
                self.layout.report_folders = Some(folders.rect);
                if folders.clicked() {
                    self.screen = Screen::Folders;
                }
            });
        });
    }
}

fn section_title(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(egui::RichText::new(title).size(21.0).strong());
    ui.label(egui::RichText::new(subtitle).size(12.5).color(MUTED));
    ui.add_space(12.0);
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
    egui::Frame::NONE
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
}

fn stat(ui: &mut egui::Ui, label: &str, value: &str) {
    egui::Frame::NONE
        .fill(STAT_BG)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(label).size(10.5).color(MUTED));
                ui.label(egui::RichText::new(value).size(15.0).strong());
            });
        });
}

fn banner(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::NONE
        .fill(theme::banner_fill(color, BG))
        .stroke(egui::Stroke::new(
            1.0,
            color.gamma_multiply(theme::BANNER_STROKE_ALPHA),
        ))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(12.5).color(color));
        });
}

fn error_help(text: &str) -> Option<&'static str> {
    match text.split(':').next().unwrap_or_default() {
        "PST-101" => Some(
            "Die Datei ist gesperrt oder nicht lesbar. Schließen Sie Outlook und prüfen Sie die Dateiberechtigungen.",
        ),
        "PST-102" => Some(
            "Die Datei ist keine PST/OST oder das Format wird nicht erkannt. Prüfen Sie die Datei und öffnen Sie sie gegebenenfalls einmal in Outlook.",
        ),
        "PST-103" => Some(
            "Die PST-Struktur ist beschädigt. Prüfen Sie die Datei mit dem Outlook-Tool scanpst.exe und lesen Sie sie danach neu ein.",
        ),
        _ => None,
    }
}

fn steps(ui: &mut egui::Ui, current: Screen) {
    let steps = [
        (Screen::Source, "Quelle"),
        (Screen::Folders, "Ordner"),
        (Screen::Target, "Ziel"),
        (Screen::Review, "Prüfen"),
        (Screen::Running, "Import"),
        (Screen::Report, "Ergebnis"),
    ];
    let current_index = steps.iter().position(|(s, _)| *s == current).unwrap_or(0);
    ui.horizontal(|ui| {
        for (index, (_, label)) in steps.iter().enumerate() {
            let done = index < current_index;
            let active = index == current_index;
            let color = if active {
                ACCENT
            } else if done {
                OK
            } else {
                MUTED
            };
            let text = if done {
                format!("✓ {label}")
            } else {
                format!("{}  {label}", index + 1)
            };
            ui.label(egui::RichText::new(text).size(12.0).color(color).strong());
            if index < steps.len() - 1 {
                ui.label(egui::RichText::new("—").size(11.0).color(MUTED));
            }
        }
    });
}

fn folder_node(ui: &mut egui::Ui, node: &mut SelectNode, first_checkbox: &mut Option<egui::Rect>) {
    ui.horizontal(|ui| {
        let mut selected = node.selected;
        let checkbox = ui.checkbox(&mut selected, "");
        if first_checkbox.is_none() {
            *first_checkbox = Some(checkbox.rect);
        }
        if checkbox.changed() {
            node.set_selected(selected);
        }
        ui.label(egui::RichText::new(&node.name).size(13.5).strong());
        ui.label(
            egui::RichText::new(format!("{} · {}", node.kind, node.item_count))
                .size(10.5)
                .color(MUTED),
        );
        if node.byte_size > 0 {
            ui.label(
                egui::RichText::new(format_bytes(node.byte_size))
                    .size(10.5)
                    .color(MUTED),
            );
        }
    });
    if !node.children.is_empty() {
        ui.indent(&node.path, |ui| {
            for child in &mut node.children {
                folder_node(ui, child, first_checkbox);
            }
        });
    }
}

fn dropped_pst(ctx: &egui::Context) -> Option<PathBuf> {
    let dropped = ctx.input(|i| i.raw.dropped_files.clone());
    dropped
        .into_iter()
        .map(|file| file.path().to_path_buf())
        .find(|path| {
            path.extension()
                .map(|e| {
                    let e = e.to_string_lossy().to_ascii_lowercase();
                    e == "pst" || e == "ost"
                })
                .unwrap_or(false)
        })
}

fn sogo_base_from_imap_host(host: &str) -> String {
    let host = host.trim().trim_end_matches('/');
    if host.starts_with("http://") || host.starts_with("https://") {
        host.to_string()
    } else {
        format!("https://{host}")
    }
}

fn count_folders(folders: &[ScannedFolder]) -> usize {
    folders.iter().map(|f| 1 + count_folders(&f.children)).sum()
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

fn account_label(user: &str, host: &str) -> String {
    if user.contains('@') {
        user.to_string()
    } else {
        format!("{user}@{host}")
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_warnings_survive_plan_recomputation() {
        let mut app = test_app();
        app.scan = Some(ScanResult::default());
        app.source = Some(PathBuf::from("test.pst"));
        app.nodes.clear();
        app.scan_warnings = vec!["PST meldet 1 Element(e), 0 sind lesbar".to_string()];
        app.warnings = app.scan_warnings.clone();

        app.recompute_plan();

        assert!(
            app.warnings
                .iter()
                .any(|warning| warning.contains("PST meldet")),
            "Scan-Warnung ging verloren: {:?}",
            app.warnings
        );
    }

    #[test]
    fn sogo_defaults_unblock_the_plan() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "benutzer@example.de".to_string();
        target.password = "app-passwort".to_string();
        target.prepare_defaults();
        assert_eq!(target.dav_host, "https://mail.example.de");
        assert_eq!(
            target.calendar_url,
            "https://mail.example.de/SOGo/dav/benutzer@example.de/Calendar/personal/"
        );
        assert_eq!(
            target.contacts_url,
            "https://mail.example.de/SOGo/dav/benutzer@example.de/Contacts/personal/"
        );
        assert!(target.validate().is_empty());
    }

    #[test]
    fn sogo_urls_follow_user_changes() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "erster@example.de".to_string();
        target.prepare_defaults();
        assert!(target.calendar_url.contains("/erster@example.de/"));

        target.user = "zweiter@example.de".to_string();
        target.prepare_defaults();
        assert!(target.calendar_url.contains("/zweiter@example.de/"));
        assert!(target.contacts_url.contains("/zweiter@example.de/"));
        assert!(!target.calendar_url.contains("/erster@example.de/"));
    }

    #[test]
    fn sogo_base_with_entry_point_does_not_duplicate_sogo() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "benutzer@example.de".to_string();
        target.prepare_defaults();

        target.base_auto = false;
        target.dav_host = "https://mail.example.de/SOGo".to_string();
        target.prepare_defaults();

        assert_eq!(
            target.calendar_url.matches("/SOGo").count(),
            1,
            "{}",
            target.calendar_url
        );
        assert_eq!(
            target.contacts_url.matches("/SOGo").count(),
            1,
            "{}",
            target.contacts_url
        );
    }

    #[test]
    fn sogo_base_follows_imap_host_until_manual_edit() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "benutzer@example.de".to_string();
        target.prepare_defaults();
        assert_eq!(target.dav_host, "https://mail.example.de");

        target.host = "mail2.example.de".to_string();
        target.prepare_defaults();
        assert_eq!(target.dav_host, "https://mail2.example.de");
        assert!(target.calendar_url.contains("mail2.example.de"));

        target.base_auto = false;
        target.dav_host = "https://sogo.example.de".to_string();
        target.host = "mail3.example.de".to_string();
        target.prepare_defaults();
        assert_eq!(target.dav_host, "https://sogo.example.de");
        assert!(target.calendar_url.contains("sogo.example.de"));
    }

    #[test]
    fn manual_sogo_urls_are_not_overwritten() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "benutzer@example.de".to_string();
        target.prepare_defaults();

        target.calendar_auto = false;
        target.contacts_auto = false;
        target.calendar_url = "https://custom.example.de/calendar/".to_string();
        target.contacts_url = "https://custom.example.de/contacts/".to_string();
        target.user = "anderer@example.de".to_string();
        target.prepare_defaults();

        assert_eq!(target.calendar_url, "https://custom.example.de/calendar/");
        assert_eq!(target.contacts_url, "https://custom.example.de/contacts/");
    }

    #[test]
    fn manual_calendar_url_does_not_freeze_contacts() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "benutzer@example.de".to_string();
        target.prepare_defaults();

        target.calendar_auto = false;
        target.calendar_url = "https://custom.example.de/calendar/".to_string();
        target.user = "anderer@example.de".to_string();
        target.prepare_defaults();

        assert_eq!(target.calendar_url, "https://custom.example.de/calendar/");
        assert!(target.contacts_url.contains("/anderer@example.de/"));
        assert!(!target.contacts_url.contains("/benutzer@example.de/"));
    }

    #[test]
    fn cleared_base_returns_to_host_tracking() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "benutzer@example.de".to_string();
        target.prepare_defaults();

        target.base_auto = false;
        target.dav_host.clear();
        target.prepare_defaults();
        assert!(
            target.base_auto,
            "leere Basis muss wieder automatisch werden"
        );
        assert_eq!(target.dav_host, "https://mail.example.de");

        target.host = "mail2.example.de".to_string();
        target.prepare_defaults();
        assert_eq!(target.dav_host, "https://mail2.example.de");
    }

    #[test]
    fn invalid_sogo_base_is_reported() {
        let mut target = TargetForm::default();
        target.host = "mail.example.de".to_string();
        target.user = "benutzer@example.de".to_string();
        target.prepare_defaults();

        target.base_auto = false;
        target.dav_host = "ftp://mail.example.de".to_string();
        target.prepare_defaults();

        assert!(target.calendar_url.is_empty());
        assert!(target.contacts_url.is_empty());
        assert!(
            target
                .url_error
                .as_deref()
                .is_some_and(|error| error.contains("http")),
            "{:?}",
            target.url_error
        );
        assert!(
            target
                .validate()
                .iter()
                .any(|error| error.contains("SOGo-URLs:")),
            "{:?}",
            target.validate()
        );
    }

    #[test]
    fn review_account_label_does_not_duplicate_host_for_email_users() {
        assert_eq!(
            account_label("benutzer@example.de", "mail.example.de"),
            "benutzer@example.de"
        );
        assert_eq!(
            account_label("benutzer", "mail.example.de"),
            "benutzer@mail.example.de"
        );
    }

    #[test]
    fn start_with_invalid_target_shows_report_error_instead_of_staying() {
        let mut app = test_app();
        app.screen = Screen::Review;
        app.report = Some(RunReport {
            outcome: RunOutcome::default(),
            total: 3,
            pending: 0,
            done: 3,
            verified: 3,
            skipped: 0,
            failed: 0,
            failures: Vec::new(),
            journal_path: std::env::temp_dir().join("stale-report.sqlite3"),
        });
        app.log.push("alter Lauf".to_string());
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        app.start_run(&ctx);
        assert_eq!(app.screen, Screen::Report);
        assert!(app.run_error.is_some(), "Startfehler muss gemeldet werden");
        assert!(app.rx.is_none(), "Es darf kein Lauf gestartet worden sein");
        assert!(
            app.report.is_none(),
            "Ein neuer Startfehler darf den alten Erfolgsbericht nicht stehen lassen"
        );
        assert!(
            app.log.is_empty(),
            "Altes Laufprotokoll muss geleert werden"
        );
    }

    #[test]
    fn successful_worker_result_switches_to_report_without_error() {
        let mut app = test_app();
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        app.running = true;
        tx.send(Msg::Done(Ok(RunReport {
            outcome: RunOutcome::default(),
            total: 2,
            pending: 0,
            done: 2,
            verified: 2,
            skipped: 0,
            failed: 0,
            failures: Vec::new(),
            journal_path: std::env::temp_dir().join("p2m-success-test.sqlite3"),
        })))
        .expect("Ergebnis senden");

        app.poll();
        assert_eq!(app.screen, Screen::Report);
        assert!(!app.running);
        assert!(app.report.is_some(), "Erfolgsbericht fehlt");
        assert!(app.run_error.is_none(), "Erfolg darf keinen Fehler setzen");
    }

    #[test]
    fn dark_theme_keeps_strong_text_light() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let style = ctx.style_of(theme);
            assert_eq!(style.visuals.strong_text_color(), TEXT);
            assert_eq!(style.visuals.text_color(), TEXT);
            assert_eq!(style.visuals.weak_text_color(), MUTED);
        }
    }

    fn test_app() -> App {
        App {
            screen: Screen::Folders,
            source: None,
            scan: None,
            scan_error: None,
            nodes: vec![SelectNode {
                path: "Posteingang".to_string(),
                name: "Posteingang".to_string(),
                kind: "Posteingang",
                item_count: 3,
                byte_size: 1024,
                selected: true,
                children: Vec::new(),
            }],
            target: TargetForm::default(),
            warnings: Vec::new(),
            scan_warnings: Vec::new(),
            plan_total: 0,
            plan_mail: 0,
            plan_cal: 0,
            plan_contacts: 0,
            plan_bytes: 0,
            rx: None,
            running: false,
            progress_done: 0,
            progress_total: 0,
            current_target: String::new(),
            log: Vec::new(),
            report: None,
            run_error: None,
            data_dir: None,
            layout: LayoutProbe::default(),
        }
    }

    const TEST_SIZE: egui::Vec2 = egui::vec2(1040.0, 760.0);

    fn run_frame_with_size(
        ctx: &egui::Context,
        app: &mut App,
        events: Vec<egui::Event>,
        size: egui::Vec2,
    ) -> LayoutProbe {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| app.draw(ui));
        output.drop_without_applying_deltas();
        app.layout.clone()
    }

    struct Harness {
        ctx: egui::Context,
        app: App,
        size: egui::Vec2,
    }

    impl Harness {
        fn new(app: App) -> Self {
            Self::with_size(app, TEST_SIZE)
        }

        fn with_size(app: App, size: egui::Vec2) -> Self {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.set_fonts(egui::FontDefinitions::default());
            Self { ctx, app, size }
        }

        fn frame(&mut self) -> LayoutProbe {
            run_frame_with_size(&self.ctx, &mut self.app, Vec::new(), self.size)
        }

        fn frame_output(&mut self) -> egui::FullOutput {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                ..Default::default()
            };
            self.ctx.run_ui(raw, |ui| self.app.draw(ui))
        }

        fn type_text(&mut self, text: &str) {
            run_frame_with_size(
                &self.ctx,
                &mut self.app,
                vec![egui::Event::Text(text.to_string())],
                self.size,
            );
        }

        fn click(&mut self, rect: egui::Rect) {
            let pos = rect.center();
            run_frame_with_size(
                &self.ctx,
                &mut self.app,
                vec![egui::Event::PointerMoved(pos)],
                self.size,
            );
            run_frame_with_size(
                &self.ctx,
                &mut self.app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                }],
                self.size,
            );
            run_frame_with_size(
                &self.ctx,
                &mut self.app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                }],
                self.size,
            );
        }
    }

    fn assert_visible(root: egui::Rect, rect: egui::Rect, name: &str) {
        assert!(
            rect.left() >= root.left() - 0.5
                && rect.right() <= root.right() + 0.5
                && rect.top() >= root.top() - 0.5
                && rect.bottom() <= root.bottom() + 0.5,
            "{name} liegt außerhalb des sichtbaren Bereichs: {rect:?} nicht in {root:?}"
        );
    }

    fn composed_over(
        foreground: egui::Color32,
        opacity: f32,
        background: egui::Color32,
    ) -> egui::Color32 {
        let alpha = (f32::from(foreground.a()) / 255.0 * opacity).clamp(0.0, 1.0);
        let mix =
            |fg: u8, bg: u8| (f32::from(fg) * alpha + f32::from(bg) * (1.0 - alpha)).round() as u8;
        egui::Color32::from_rgb(
            mix(foreground.r(), background.r()),
            mix(foreground.g(), background.g()),
            mix(foreground.b(), background.b()),
        )
    }

    fn collect_painted_text(shape: &egui::Shape, out: &mut Vec<(String, egui::Color32, f32)>) {
        match shape {
            egui::Shape::Text(text) => {
                let fallback = text.override_text_color.unwrap_or(text.fallback_color);
                for section in &text.galley.job.sections {
                    let color = if text.override_text_color.is_some()
                        || section.format.color == egui::Color32::PLACEHOLDER
                    {
                        fallback
                    } else {
                        section.format.color
                    };
                    out.push((text.galley.job.text.clone(), color, text.opacity_factor));
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_painted_text(shape, out);
                }
            }
            _ => {}
        }
    }

    fn assert_painted_text_is_light(output: &egui::FullOutput, screen: &str) {
        let mut painted = Vec::new();
        for clipped in &output.shapes {
            collect_painted_text(&clipped.shape, &mut painted);
        }
        assert!(
            !painted.is_empty(),
            "{screen}: kein gezeichneter Text gefunden; der Kontrasttest wäre leer"
        );
        for (text, color, opacity) in painted {
            let painted_color = composed_over(color, opacity, CARD);
            let ratio = theme::contrast_ratio(painted_color, CARD);
            assert!(
                ratio >= 4.5,
                "{screen}: Text {text:?} wird mit {painted_color:?} gezeichnet; Kontrast auf CARD ist nur {ratio:.2}:1"
            );
        }
    }

    #[test]
    fn disabled_and_empty_states_keep_readable_text() {
        let mut app = test_app();
        app.screen = Screen::Source;
        let mut ui = Harness::new(app);
        ui.ctx.set_fonts(egui::FontDefinitions::default());
        let empty_source = ui.frame_output();
        assert_painted_text_is_light(&empty_source, "Quelle ohne Datei");
        empty_source.drop_without_applying_deltas();

        let mut app = test_app();
        app.screen = Screen::Target;
        let mut ui = Harness::new(app);
        ui.ctx.set_fonts(egui::FontDefinitions::default());
        let invalid_target = ui.frame_output();
        assert_painted_text_is_light(&invalid_target, "Ziel ohne Eingaben");
        invalid_target.drop_without_applying_deltas();

        let mut app = test_app();
        app.screen = Screen::Review;
        app.plan_total = 0;
        let mut ui = Harness::new(app);
        ui.ctx.set_fonts(egui::FontDefinitions::default());
        let empty_review = ui.frame_output();
        assert_painted_text_is_light(&empty_review, "Prüfen ohne Plan");
        empty_review.drop_without_applying_deltas();
    }

    #[test]
    fn every_painted_ui_text_has_light_contrast() {
        let fixture = include_bytes!("../tests/fixtures/migration-sample.pst");
        let dir = tempfile::tempdir().expect("temporäres Verzeichnis");
        let path = dir.path().join("migration-sample.pst");
        std::fs::write(&path, fixture).expect("PST-Fixture schreiben");

        let mut app = test_app();
        app.screen = Screen::Source;
        app.load_source(path);
        app.data_dir = Some(dir.path().to_path_buf());
        let mut ui = Harness::new(app);
        // Use the real bundled fonts here: the text colour test must inspect
        // the same galleys the desktop build paints.
        ui.ctx.set_fonts(egui::FontDefinitions::default());

        let source = ui.frame_output();
        assert_painted_text_is_light(&source, "Quelle");
        source.drop_without_applying_deltas();

        ui.app.screen = Screen::Folders;
        for node in &mut ui.app.nodes {
            node.set_selected(true);
        }
        let folders = ui.frame_output();
        assert_painted_text_is_light(&folders, "Ordner");
        folders.drop_without_applying_deltas();

        ui.app.target.host = "mail.example.de".to_string();
        ui.app.target.user = "benutzer@example.de".to_string();
        ui.app.target.password = "app-passwort".to_string();
        assert!(ui.app.go_to_target());
        let target = ui.frame_output();
        assert_painted_text_is_light(&target, "Ziel");
        target.drop_without_applying_deltas();

        assert!(ui.app.review_plan());
        let review = ui.frame_output();
        assert_painted_text_is_light(&review, "Prüfen");
        review.drop_without_applying_deltas();

        ui.app.screen = Screen::Running;
        ui.app.running = true;
        ui.app.progress_done = 1;
        ui.app.progress_total = 3;
        ui.app.current_target = "INBOX".to_string();
        ui.app.log.push("Start: INBOX · 3 Elemente".to_string());
        let running = ui.frame_output();
        assert_painted_text_is_light(&running, "Import");
        running.drop_without_applying_deltas();

        ui.app.running = false;
        ui.app.screen = Screen::Report;
        ui.app.run_error = Some("IMAP: Verbindung fehlgeschlagen".to_string());
        ui.app.report = Some(RunReport {
            outcome: RunOutcome::default(),
            total: 0,
            pending: 0,
            done: 0,
            verified: 0,
            skipped: 0,
            failed: 0,
            failures: Vec::new(),
            journal_path: dir.path().join("journal.sqlite3"),
        });
        let report = ui.frame_output();
        assert_painted_text_is_light(&report, "Ergebnis");
        report.drop_without_applying_deltas();
    }

    #[test]
    fn headless_target_typing_keeps_auto_urls_in_sync() {
        let mut app = test_app();
        app.screen = Screen::Target;
        let mut harness = Harness::new(app);

        let layout = harness.frame();
        harness.click(layout.target_host.expect("Host-Feld"));
        harness.type_text("mail.example.de");
        harness.frame();
        assert_eq!(harness.app.target.dav_host, "https://mail.example.de");

        let layout = harness.frame();
        harness.click(layout.target_user.expect("Benutzer-Feld"));
        harness.type_text("benutzer@example.de");
        harness.frame();
        assert!(
            harness
                .app
                .target
                .calendar_url
                .contains("/benutzer@example.de/")
        );
        assert!(harness.app.target.contacts_auto);

        let generated = harness.app.target.calendar_url.clone();
        let layout = harness.frame();
        harness.click(layout.target_calendar.expect("Kalender-Feld"));
        harness.type_text("x");
        harness.frame();
        assert!(!harness.app.target.calendar_auto);
        assert!(harness.app.target.contacts_auto);
        assert_ne!(harness.app.target.calendar_url, generated);

        harness.app.target.user = "anderer@example.de".to_string();
        harness.frame();
        assert!(
            harness
                .app
                .target
                .contacts_url
                .contains("/anderer@example.de/")
        );
        assert_ne!(harness.app.target.calendar_url, generated);

        let layout = harness.frame();
        harness.click(layout.target_sogo_button.expect("SOGo-Button"));
        harness.frame();
        assert!(harness.app.target.calendar_auto);
        assert!(harness.app.target.contacts_auto);
        assert!(
            harness
                .app
                .target
                .calendar_url
                .contains("/anderer@example.de/")
        );
        assert_ne!(harness.app.target.calendar_url, generated);
    }

    #[test]
    fn headless_pst_load_select_folders_start_and_report_error() {
        let fixture = include_bytes!("../tests/fixtures/migration-sample.pst");
        let dir = tempfile::tempdir().expect("temporäres Verzeichnis");
        let path = dir.path().join("migration-sample.pst");
        std::fs::write(&path, fixture).expect("PST-Fixture schreiben");

        let mut app = test_app();
        app.screen = Screen::Source;
        app.load_source(path);
        assert!(
            app.scan.is_some(),
            "PST-Fixture muss lesbar sein: {:?}",
            app.scan_error
        );
        assert!(!app.nodes.is_empty(), "Ordnerbaum darf nicht leer sein");
        let mut ui = Harness::new(app);

        let source_layout = ui.frame();
        assert_visible(
            source_layout.root.expect("Quellbereich"),
            source_layout.source_next.expect("Weiter-Button"),
            "Weiter zu den Ordnern",
        );
        ui.click(source_layout.source_next.expect("Weiter-Button"));
        assert_eq!(ui.app.screen, Screen::Folders);

        let initial_layout = ui.frame();
        let checkbox = initial_layout.folder_checkbox.expect("Ordner-Checkbox");
        let selected_before = ui
            .app
            .nodes
            .iter()
            .map(SelectNode::selected_count)
            .sum::<usize>();
        ui.click(checkbox);
        let selected_after = ui
            .app
            .nodes
            .iter()
            .map(SelectNode::selected_count)
            .sum::<usize>();
        assert_ne!(
            selected_before, selected_after,
            "Ein Klick auf die Ordner-Checkbox muss die Auswahl ändern"
        );
        assert_eq!(ui.app.screen, Screen::Folders);

        let selection_layout = ui.frame();
        ui.click(selection_layout.folders_select_all.expect("Alle auswählen"));
        assert!(
            ui.app.nodes.iter().all(|node| node.selected_count() > 0),
            "Alle auswählen muss den Ordnerbaum markieren"
        );
        let folders_layout = ui.frame();
        assert_visible(
            folders_layout.root.expect("Ordnerbereich"),
            folders_layout.folders_next.expect("Weiter zum Ziel"),
            "Weiter zum Ziel",
        );
        assert_visible(
            folders_layout.root.expect("Ordnerbereich"),
            folders_layout.folders_back.expect("Zurück"),
            "Zurück",
        );
        let list = folders_layout.folder_list.expect("Ordnerliste");
        let nav = folders_layout.folders_nav.expect("Ordner-Navigation");
        assert!(
            list.bottom() <= nav.top() + 0.5,
            "Ordnerliste verdeckt die Navigation: {list:?} / {nav:?}"
        );
        ui.click(folders_layout.folders_next.expect("Weiter zum Ziel"));
        assert_eq!(ui.app.screen, Screen::Target);

        ui.app.target.host = "mail.example.de".to_string();
        ui.app.target.user = "benutzer@example.de".to_string();
        ui.app.target.password = "app-passwort".to_string();
        let target_layout = ui.frame();
        assert!(
            ui.app.target.validate().is_empty(),
            "Vorbelegung muss das Formular gültig machen: {:?}",
            ui.app.target.validate()
        );
        assert_visible(
            target_layout.root.expect("Zielbereich"),
            target_layout.target_plan.expect("Plan prüfen"),
            "Plan prüfen",
        );
        assert_visible(
            target_layout.root.expect("Zielbereich"),
            target_layout.target_back.expect("Zurück"),
            "Zurück",
        );
        assert_visible(
            target_layout.root.expect("Zielbereich"),
            target_layout.imap_card.expect("IMAP-Karte"),
            "IMAP-Karte",
        );
        assert_visible(
            target_layout.root.expect("Zielbereich"),
            target_layout.dav_card.expect("SOGo-Karte"),
            "SOGo-Karte",
        );
        assert!(
            target_layout.imap_card.unwrap().bottom()
                <= target_layout.target_nav.unwrap().top() + 0.5,
            "IMAP-Karte liegt unter der Navigation"
        );
        assert!(
            target_layout.dav_card.unwrap().bottom()
                <= target_layout.target_nav.unwrap().top() + 0.5,
            "SOGo-Karte liegt unter der Navigation"
        );

        ui.click(target_layout.target_plan.expect("Plan prüfen"));
        assert_eq!(ui.app.screen, Screen::Review);
        assert!(ui.app.plan_total > 0, "Der Plan muss Elemente enthalten");
        assert!(ui.app.plan_cal >= 1, "Kalender-Termin fehlt im Plan");
        assert!(ui.app.plan_contacts >= 1, "Kontakt fehlt im Plan");
        assert!(
            ui.app.warnings.is_empty(),
            "Planwarnungen: {:?}",
            ui.app.warnings
        );

        let review_layout = ui.frame();
        assert_visible(
            review_layout.root.expect("Prüfbereich"),
            review_layout.review_start.expect("Migration starten"),
            "Migration starten",
        );

        // The unreachable loopback target makes the worker fail fast. The UI
        // must leave Running and show the error instead of staying stuck.
        ui.app.target.host = "127.0.0.1".to_string();
        ui.app.target.port = "1".to_string();
        ui.app.target.tls = false;
        ui.app.data_dir = Some(dir.path().to_path_buf());
        ui.click(review_layout.review_start.expect("Migration starten"));
        assert_eq!(ui.app.screen, Screen::Running);
        assert!(ui.app.rx.is_some(), "Der Lauf muss einen Kanal haben");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while ui.app.screen == Screen::Running && std::time::Instant::now() < deadline {
            // Use the real App::draw path: it is what polls the worker channel
            // and requests repaints in the desktop build.
            ui.frame();
            if ui.app.screen == Screen::Running {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        assert_eq!(
            ui.app.screen,
            Screen::Report,
            "Der Lauf darf nach einem Verbindungsfehler nicht in Running hängen"
        );
        let error = ui
            .app
            .run_error
            .as_deref()
            .expect("Ein Startfehler muss sichtbar gemeldet werden")
            .to_string();
        assert!(!error.is_empty(), "Die Fehlermeldung darf nicht leer sein");
        assert!(
            error.to_ascii_lowercase().contains("imap")
                || error.to_ascii_lowercase().contains("verbind")
                || error.contains("Verbindung")
                || error.contains("Netzwerk"),
            "Fehlermeldung nennt die Verbindung nicht: {error}"
        );

        let report = ui.frame_output();
        let mut painted = Vec::new();
        for clipped in &report.shapes {
            collect_painted_text(&clipped.shape, &mut painted);
        }
        assert!(
            painted.iter().any(|(text, _, _)| text.contains(&error)),
            "Die Fehlermeldung wird im Ergebnisbildschirm nicht gezeichnet: {error:?}"
        );
        report.drop_without_applying_deltas();
    }

    #[test]
    fn target_actions_stay_visible_at_minimum_window_size() {
        let mut app = test_app();
        app.screen = Screen::Target;
        app.target.host = "mail.example.de".to_string();
        app.target.user = "benutzer@example.de".to_string();
        app.target.password = "app-passwort".to_string();
        let mut ui = Harness::with_size(app, egui::vec2(860.0, 620.0));
        let layout = ui.frame();
        let root = layout.root.expect("Zielbereich");
        assert_visible(
            root,
            layout.target_plan.expect("Plan prüfen"),
            "Plan prüfen",
        );
        assert_visible(root, layout.target_back.expect("Zurück"), "Zurück");
    }

    #[test]
    fn report_actions_stay_visible_at_minimum_window_size() {
        let mut app = test_app();
        app.screen = Screen::Report;
        app.run_error =
            Some("Ein längerer Fehlertext, der im Ergebnis sichtbar bleiben muss.".to_string());
        app.report = Some(RunReport {
            outcome: RunOutcome::default(),
            total: 100,
            pending: 10,
            done: 80,
            verified: 70,
            skipped: 10,
            failed: 10,
            failures: (0..100)
                .map(|index| {
                    (
                        format!("Element-{index}"),
                        "IMAP".to_string(),
                        "Fehler".to_string(),
                    )
                })
                .collect(),
            journal_path: std::env::temp_dir().join("report-action.sqlite3"),
        });
        let mut ui = Harness::with_size(app, egui::vec2(860.0, 620.0));
        let layout = ui.frame();
        let root = layout.root.expect("Ergebnisbereich");
        assert_visible(
            root,
            layout.report_new.expect("Neue Migration"),
            "Neue Migration",
        );
        assert_visible(
            root,
            layout.report_folders.expect("Zur Ordnerauswahl"),
            "Zur Ordnerauswahl",
        );
    }

    #[test]
    fn review_action_stays_visible_at_minimum_window_size() {
        let fixture = include_bytes!("../tests/fixtures/migration-sample.pst");
        let dir = tempfile::tempdir().expect("temporäres Verzeichnis");
        let path = dir.path().join("migration-sample.pst");
        std::fs::write(&path, fixture).expect("PST-Fixture schreiben");

        let mut app = test_app();
        app.screen = Screen::Source;
        app.load_source(path);
        app.target.host = "mail.example.de".to_string();
        app.target.user = "benutzer@example.de".to_string();
        app.target.password = "app-passwort".to_string();
        assert!(app.go_to_target());
        assert!(app.review_plan());
        app.warnings = (0..10)
            .map(|index| format!("Warnung {index} mit einer längeren Erklärung"))
            .collect();
        app.run_error =
            Some("Ein längerer Fehlertext, der im Prüfschritt sichtbar bleiben muss.".to_string());

        let mut ui = Harness::with_size(app, egui::vec2(860.0, 620.0));
        let layout = ui.frame();
        assert_visible(
            layout.root.expect("Prüfbereich"),
            layout.review_start.expect("Migration starten"),
            "Migration starten bei minimaler Fenstergröße",
        );
    }

    fn long_folder_app() -> App {
        let mut app = test_app();
        app.nodes = (0..120)
            .map(|index| SelectNode {
                path: format!("Archiv/Ordner-{index}"),
                name: format!("Ordner {index}"),
                kind: "Ordner",
                item_count: 1,
                byte_size: 64,
                selected: true,
                children: Vec::new(),
            })
            .collect();
        app
    }

    #[test]
    fn long_folder_list_keeps_navigation_visible() {
        for size in [TEST_SIZE, egui::vec2(860.0, 620.0)] {
            let mut ui = Harness::with_size(long_folder_app(), size);
            let layout = ui.frame();
            let root = layout.root.expect("Ordnerbereich");
            let nav = layout.folders_nav.expect("Ordner-Navigation");
            let list = layout.folder_list.expect("Ordnerliste");
            assert_visible(
                root,
                layout.folders_next.expect("Weiter-Button"),
                "Weiter-Button",
            );
            assert_visible(
                root,
                layout.folders_back.expect("Zurück-Button"),
                "Zurück-Button",
            );
            assert!(
                nav.top() < root.bottom(),
                "Ordner-Navigation ist nicht sichtbar"
            );
            assert!(
                list.bottom() <= nav.top() + 0.5,
                "Lange Ordnerliste verdeckt die Navigation bei {size:?}: {list:?} / {nav:?}"
            );
        }
    }
}

fn open_folder(file: &Path) {
    let dir = file.parent().unwrap_or(file);
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

fn run_worker(
    plan: p2m_core::domain::MigrationPlan,
    config: RunConfig,
    source: PathBuf,
    source_hash: String,
    journal_path: PathBuf,
    tx: mpsc::Sender<Msg>,
    ctx: egui::Context,
) -> Result<RunReport> {
    let reader = PstReader::open(&source)?;
    let imap_cfg = config
        .imap
        .as_ref()
        .ok_or_else(|| Error::new(ErrorCode::ConfigInvalid, "IMAP-Konfiguration fehlt"))?;
    let dav_cfg = config
        .dav
        .as_ref()
        .ok_or_else(|| Error::new(ErrorCode::ConfigInvalid, "DAV-Konfiguration fehlt"))?;
    let mut imap = ImapTarget::connect(
        &imap_cfg.host,
        imap_cfg.port,
        imap_cfg.tls,
        &imap_cfg.user,
        &imap_cfg.password,
    )?;
    let mut dav = DavTarget::new(&dav_cfg.user, &dav_cfg.password);
    let journal = Journal::open_or_resume(
        &journal_path,
        &source.to_string_lossy(),
        &source_hash,
        &config.target_key(),
    )?;
    let scan = ScanResult {
        folders: plan.folders.clone(),
        ..Default::default()
    };
    let total = plan.items.len();

    let mut progress = |event: ProgressEvent| {
        let _ = tx.send(Msg::Progress(event));
        ctx.request_repaint();
    };
    let outcome = run_migration(
        &plan,
        &scan,
        &journal,
        &reader,
        &StandardRenderer,
        &mut imap,
        &mut dav,
        config.verify_percent.min(100),
        true,
        &mut progress,
    )?;
    let summary = journal.summary()?;
    let failures = journal.failures()?;
    Ok(RunReport {
        outcome,
        total,
        pending: summary.pending,
        done: summary.done,
        verified: summary.verified,
        skipped: summary.skipped,
        failed: summary.failed,
        failures,
        journal_path,
    })
}
