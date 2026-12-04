//! End-to-end migration test without mailcow/SOGo.
//!
//! Starts a small IMAP server (CREATE/SELECT/APPEND including APPENDUID) and a
//! small DAV server (GET 404 followed by PUT) on loopback, then runs the real
//! `Engine` with the real `ImapTarget` and `DavTarget` against them. This
//! covers the actual write path, not just rendering or planning.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use p2m_core::engine::{DavSink, RunOutcome, run_migration};
use p2m_core::error::Result;
use p2m_core::journal::{Journal, RunSummary};
use p2m_core::plan::build_plan;
use p2m_formats::StandardRenderer;
use p2m_pst::reader::PstReader;
use p2m_targets::dav::DavTarget;
use p2m_targets::imap::ImapTarget;

const MAIL_FIXTURE: &[u8] = include_bytes!("fixtures/mail-sample.pst");
const MIXED_FIXTURE: &[u8] = include_bytes!("fixtures/migration-sample.pst");
const APPOINTMENT_FIXTURE: &[u8] = include_bytes!("fixtures/appointments-no-subnode.pst");
const TEST_USER: &str = "migration@example.test";
const TEST_PASSWORD: &str = "app-password";

#[derive(Debug, Clone)]
struct AppendRecord {
    command: String,
    mailbox: String,
    body: Vec<u8>,
}

struct MockImap {
    port: u16,
    appends: Arc<Mutex<Vec<AppendRecord>>>,
    commands: Arc<Mutex<Vec<String>>>,
}

impl MockImap {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock IMAP");
        let port = listener.local_addr().unwrap().port();
        let appends: Arc<Mutex<Vec<AppendRecord>>> = Arc::default();
        let commands: Arc<Mutex<Vec<String>>> = Arc::default();

        let thread_appends = Arc::clone(&appends);
        let thread_commands = Arc::clone(&commands);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let appends = Arc::clone(&thread_appends);
                let commands = Arc::clone(&thread_commands);
                std::thread::spawn(move || {
                    if let Err(err) = serve_imap(stream, appends, commands) {
                        eprintln!("mock IMAP connection ended: {err}");
                    }
                });
            }
        });

        Self {
            port,
            appends,
            commands,
        }
    }

    fn appends(&self) -> Vec<AppendRecord> {
        self.appends.lock().unwrap().clone()
    }

    fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }
}

fn serve_imap(
    stream: TcpStream,
    appends: Arc<Mutex<Vec<AppendRecord>>>,
    commands: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    writer.write_all(b"* OK [CAPABILITY IMAP4rev1 UIDPLUS] mock ready\r\n")?;
    writer.flush()?;

    let mut folders: HashSet<String> = HashSet::new();
    let mut authenticated = false;
    let mut next_uid = 1u32;

    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        if line.is_empty() {
            continue;
        }
        commands.lock().unwrap().push(line.clone());

        let Some((tag, rest)) = line.split_once(' ') else {
            continue;
        };
        let upper = rest.to_ascii_uppercase();

        if upper.starts_with("APPEND ") {
            if !authenticated {
                writer.write_all(
                    format!("{tag} NO [AUTHENTICATIONFAILED] login required\r\n").as_bytes(),
                )?;
                writer.flush()?;
                continue;
            }
            let size = append_literal_size(rest).expect("APPEND literal size");
            let mailbox = rest
                .strip_prefix("APPEND ")
                .unwrap_or(rest)
                .split(" (")
                .next()
                .unwrap_or(rest)
                .trim()
                .to_string();
            writer.write_all(b"+ Ready for literal data\r\n")?;
            writer.flush()?;

            let mut body = vec![0u8; size];
            reader.read_exact(&mut body)?;
            // The synchronizing literal is followed by CRLF.
            let mut trailer = [0u8; 2];
            reader.read_exact(&mut trailer)?;

            appends.lock().unwrap().push(AppendRecord {
                command: line.clone(),
                mailbox,
                body,
            });

            let uid = next_uid;
            next_uid += 1;
            writer.write_all(
                format!("* 1 EXISTS\r\n{tag} OK [APPENDUID 777 {uid}] APPEND completed\r\n")
                    .as_bytes(),
            )?;
            writer.flush()?;
        } else if upper.starts_with("SELECT ") {
            if !authenticated {
                writer.write_all(
                    format!("{tag} NO [AUTHENTICATIONFAILED] login required\r\n").as_bytes(),
                )?;
                writer.flush()?;
                continue;
            }
            let folder = rest.strip_prefix("SELECT ").unwrap_or(rest).trim();
            let exists = folders.contains(folder);
            if exists {
                writer.write_all(
                    format!(
                        "* 1 EXISTS\r\n* 0 RECENT\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
                    )
                    .as_bytes(),
                )?;
            } else {
                writer
                    .write_all(format!("{tag} NO [NONEXISTENT] no such mailbox\r\n").as_bytes())?;
            }
            writer.flush()?;
        } else if upper.starts_with("CREATE ") {
            if !authenticated {
                writer.write_all(
                    format!("{tag} NO [AUTHENTICATIONFAILED] login required\r\n").as_bytes(),
                )?;
                writer.flush()?;
                continue;
            }
            let folder = rest.strip_prefix("CREATE ").unwrap_or(rest).trim();
            folders.insert(folder.to_string());
            writer.write_all(format!("{tag} OK CREATE completed\r\n").as_bytes())?;
            writer.flush()?;
        } else if upper.starts_with("LOGIN ") {
            let credentials_match = rest.contains(TEST_USER) && rest.contains(TEST_PASSWORD);
            if credentials_match {
                authenticated = true;
                writer.write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())?;
            } else {
                writer.write_all(
                    format!("{tag} NO [AUTHENTICATIONFAILED] invalid credentials\r\n").as_bytes(),
                )?;
            }
            writer.flush()?;
        } else if upper.starts_with("CAPABILITY") {
            writer.write_all(
                format!("* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK CAPABILITY completed\r\n")
                    .as_bytes(),
            )?;
            writer.flush()?;
        } else if upper.starts_with("LOGOUT") {
            writer
                .write_all(format!("* BYE logout\r\n{tag} OK LOGOUT completed\r\n").as_bytes())?;
            writer.flush()?;
            return Ok(());
        } else {
            writer.write_all(format!("{tag} OK completed\r\n").as_bytes())?;
            writer.flush()?;
        }
    }
}

fn append_literal_size(rest: &str) -> Option<usize> {
    let open = rest.rfind('{')?;
    let close = rest[open..].find('}')? + open;
    rest[open + 1..close].trim().parse().ok()
}

#[derive(Debug, Clone)]
struct DavRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl DavRequest {
    fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }
}

struct MockDav {
    port: u16,
    requests: Arc<Mutex<Vec<DavRequest>>>,
}

impl MockDav {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock DAV");
        let port = listener.local_addr().unwrap().port();
        let requests: Arc<Mutex<Vec<DavRequest>>> = Arc::default();
        let resources: Arc<Mutex<HashSet<String>>> = Arc::default();

        let thread_requests = Arc::clone(&requests);
        let thread_resources = Arc::clone(&resources);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let requests = Arc::clone(&thread_requests);
                let resources = Arc::clone(&thread_resources);
                std::thread::spawn(move || {
                    if let Err(err) = serve_dav(stream, requests, resources) {
                        eprintln!("mock DAV connection ended: {err}");
                    }
                });
            }
        });

        Self { port, requests }
    }

    fn requests(&self) -> Vec<DavRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn puts(&self) -> Vec<DavRequest> {
        self.requests()
            .into_iter()
            .filter(|request| request.method == "PUT")
            .collect()
    }
}

fn serve_dav(
    stream: TcpStream,
    requests: Arc<Mutex<Vec<DavRequest>>>,
    resources: Arc<Mutex<HashSet<String>>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut stream = stream;
    let (method, path, headers, body) = read_http_request(&mut stream)?;
    let method_upper = method.to_ascii_uppercase();

    requests.lock().unwrap().push(DavRequest {
        method: method_upper.clone(),
        path: path.clone(),
        headers,
        body,
    });

    if method_upper == "PUT" {
        resources.lock().unwrap().insert(path);
        stream.write_all(
            b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nETag: \"mock-etag\"\r\nConnection: close\r\n\r\n",
        )?;
    } else if method_upper == "GET" && resources.lock().unwrap().contains(&path) {
        // A repeated migration must see the existing resource and skip the PUT.
        stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nETag: \"mock-etag\"\r\nConnection: close\r\n\r\n",
        )?;
    } else {
        stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
    }
    stream.flush()
}

fn read_http_request(
    stream: &mut TcpStream,
) -> std::io::Result<(String, String, Vec<(String, String)>, Vec<u8>)> {
    let mut reader = BufReader::new(&mut *stream);

    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }

    let length = header(&headers, "content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body)?;
    }

    Ok((method, path, headers, body))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn includes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn preview(bytes: &[u8]) -> String {
    let end = bytes.len().min(512);
    format!(
        "{}… ({} bytes total)",
        String::from_utf8_lossy(&bytes[..end]),
        bytes.len()
    )
}

fn write_fixture(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write PST fixture");
    path
}

fn migrate_fixture(
    source: &Path,
    imap_port: u16,
    dav: &mut DavTarget,
    calendar_url: &str,
    contacts_url: &str,
    journal_path: &Path,
    target_key: &str,
) -> Result<(RunOutcome, RunSummary, Journal, Vec<String>)> {
    let reader = PstReader::open(source)?;
    let scan = reader.scan()?;
    let plan = build_plan(
        &scan,
        source.to_path_buf(),
        &[],
        &[],
        calendar_url,
        contacts_url,
        None,
    )?;
    let source_ids = plan
        .items
        .iter()
        .map(|item| item.source.source_id.clone())
        .collect();
    let journal = Journal::open_or_resume(
        journal_path,
        &source.display().to_string(),
        "mock-fixture-hash",
        target_key,
    )?;

    let mut imap = ImapTarget::connect("127.0.0.1", imap_port, false, TEST_USER, TEST_PASSWORD)?;
    let outcome = run_migration(
        &plan,
        &scan,
        &journal,
        &reader,
        &StandardRenderer,
        &mut imap,
        dav,
        0,
        true,
        &mut |_| {},
    )?;
    let summary = journal.summary()?;
    Ok((outcome, summary, journal, source_ids))
}

#[test]
fn migration_writes_appointments_without_subnode_tree() {
    let imap = MockImap::start();
    let dav = MockDav::start();
    let work = tempfile::tempdir().expect("temp migration dir");
    let source = write_fixture(work.path(), "appointments.pst", APPOINTMENT_FIXTURE);
    let calendar_url = format!(
        "http://127.0.0.1:{}/SOGo/dav/migration/Calendar/personal/",
        dav.port
    );
    let contacts_url = format!(
        "http://127.0.0.1:{}/SOGo/dav/migration/Contacts/personal/",
        dav.port
    );
    let mut dav_target = DavTarget::new_for_local_http(TEST_USER, TEST_PASSWORD);

    let (outcome, summary, journal, source_ids) = migrate_fixture(
        &source,
        imap.port,
        &mut dav_target,
        &calendar_url,
        &contacts_url,
        &work.path().join("appointment.sqlite3"),
        &format!("mock-appointment:{}", dav.port),
    )
    .expect("appointment migration succeeds");

    assert_eq!(outcome.failed, 0, "appointment failures: {outcome:?}");
    assert_eq!(outcome.written, 7, "appointment outcome: {outcome:?}");
    assert_eq!(summary.done, 7, "appointment journal: {summary:?}");
    assert!(
        imap.appends().is_empty(),
        "appointment must not APPEND mail"
    );
    for source_id in &source_ids {
        let (_, delivery) = journal
            .describe(source_id)
            .expect("read appointment journal");
        let delivery = delivery.expect("appointment DAV journal entry");
        assert_eq!(delivery.etag.as_deref(), Some("\"mock-etag\""));
    }

    let puts = dav.puts();
    assert_eq!(puts.len(), 7, "one calendar PUT per appointment: {puts:?}");
    let mut paths = std::collections::HashSet::new();
    for put in &puts {
        assert!(
            put.header("content-type")
                .is_some_and(|value| value.contains("text/calendar")),
            "calendar content type: {:?}",
            put.headers
        );
        assert!(
            includes(&put.body, b"BEGIN:VEVENT"),
            "calendar body has no VEVENT: {}",
            preview(&put.body)
        );
        assert!(
            includes(&put.body, b"SUMMARY:Pfingstsonntag"),
            "calendar body has the wrong summary: {}",
            preview(&put.body)
        );
        assert!(
            put.path.contains("Calendar"),
            "calendar PUT path: {}",
            put.path
        );
        paths.insert(put.path.clone());
    }
    assert_eq!(
        paths.len(),
        7,
        "each appointment needs its own DAV resource"
    );
}

#[test]
fn migration_writes_mail_calendar_and_contact_to_local_mocks() {
    let imap = MockImap::start();
    let dav = MockDav::start();
    let work = tempfile::tempdir().expect("temp migration dir");

    let mail_path = write_fixture(work.path(), "mail.pst", MAIL_FIXTURE);
    let mixed_path = write_fixture(work.path(), "mixed.pst", MIXED_FIXTURE);
    let calendar_url = format!(
        "http://127.0.0.1:{}/SOGo/dav/migration/Calendar/personal/",
        dav.port
    );
    let contacts_url = format!(
        "http://127.0.0.1:{}/SOGo/dav/migration/Contacts/personal/",
        dav.port
    );

    let mut production_dav = DavTarget::new(TEST_USER, TEST_PASSWORD);
    assert!(
        production_dav.ensure_collection(&calendar_url).is_err(),
        "production DAV must reject plain HTTP"
    );
    assert!(
        production_dav
            .ensure_collection("https://mail.example.test/SOGo/dav/migration/Calendar/personal/")
            .is_ok(),
        "production DAV must accept an HTTPS collection"
    );
    let mut dav_target = DavTarget::new_for_local_http(TEST_USER, TEST_PASSWORD);

    // Two real single-source migrations, exactly like the application. Both
    // use the shared p2m-core runner that run_worker also calls.
    let (mail_outcome, mail_summary, mail_journal, mail_ids) = migrate_fixture(
        &mail_path,
        imap.port,
        &mut dav_target,
        &calendar_url,
        &contacts_url,
        &work.path().join("mail.sqlite3"),
        &format!("mock-imap:{}", imap.port),
    )
    .expect("mail migration succeeds");

    assert_eq!(mail_outcome.failed, 0, "mail failures: {mail_outcome:?}");
    assert_eq!(mail_outcome.written, 1, "mail outcome: {mail_outcome:?}");
    assert_eq!(mail_summary.done, 1, "mail journal: {mail_summary:?}");
    let (_, mail_delivery) = mail_journal
        .describe(&mail_ids[0])
        .expect("read mail journal");
    let mail_delivery = mail_delivery.expect("mail delivery journal entry");
    assert_eq!(
        mail_delivery.uid_validity,
        Some(777),
        "APPENDUID UIDVALIDITY"
    );
    assert_eq!(mail_delivery.uid, Some(1), "APPENDUID UID");
    assert!(dav.puts().is_empty(), "mail migration must not write DAV");
    let appends = imap.appends();
    assert_eq!(appends.len(), 1, "exactly one IMAP APPEND");
    let append = &appends[0];
    assert!(
        append.command.contains("APPEND"),
        "APPEND command: {}",
        append.command
    );
    assert_eq!(
        append.mailbox.trim_matches('"'),
        "Top of Outlook data file.Sample2",
        "APPEND went to the wrong mailbox"
    );
    assert!(
        includes(&append.body, b"Subject: Here is a sample message"),
        "APPEND body has no subject: {}",
        preview(&append.body)
    );
    assert!(
        includes(&append.body, b"MIME-Version"),
        "APPEND body has no MIME headers: {}",
        preview(&append.body)
    );
    let commands = imap.commands();
    assert!(
        commands.iter().any(|command| command.contains("LOGIN ")
            && command.contains(TEST_USER)
            && command.contains(TEST_PASSWORD)),
        "LOGIN with the configured credentials was not exercised"
    );
    assert!(
        commands.iter().any(|command| command.contains("CREATE ")
            && command.contains("Top of Outlook data file.Sample2")),
        "folder creation for the APPEND mailbox was not exercised"
    );

    let (dav_outcome, dav_summary, dav_journal, dav_ids) = migrate_fixture(
        &mixed_path,
        imap.port,
        &mut dav_target,
        &calendar_url,
        &contacts_url,
        &work.path().join("calendar.sqlite3"),
        &format!("mock-dav:{}", dav.port),
    )
    .expect("calendar/contact migration succeeds");

    assert_eq!(dav_outcome.failed, 0, "DAV failures: {dav_outcome:?}");
    assert_eq!(dav_outcome.written, 2, "DAV outcome: {dav_outcome:?}");
    assert_eq!(dav_summary.done, 2, "DAV journal: {dav_summary:?}");
    for source_id in &dav_ids {
        let (_, delivery) = dav_journal.describe(source_id).expect("read DAV journal");
        let delivery = delivery.expect("DAV delivery journal entry");
        assert!(
            delivery.etag.as_deref() == Some("\"mock-etag\""),
            "DAV ETag was not consumed for {source_id}: {:?}",
            delivery.etag
        );
    }
    assert_eq!(imap.appends().len(), 1, "DAV run must not APPEND mail");

    let puts = dav.puts();
    assert_eq!(puts.len(), 2, "one PUT per calendar/contact: {puts:?}");
    let requests = dav.requests();
    for put in &puts {
        assert!(
            put.header("if-none-match") == Some("*"),
            "PUT must be insert-only with If-None-Match: *: {:?}",
            put.headers
        );
        assert!(
            put.header("authorization")
                .is_some_and(|value| value.starts_with("Basic ")),
            "PUT must carry Basic auth: {:?}",
            put.headers
        );
        let put_index = requests
            .iter()
            .position(|request| request.method == "PUT" && request.path == put.path)
            .expect("PUT request recorded");
        assert!(
            requests[..put_index]
                .iter()
                .any(|request| request.method == "GET" && request.path == put.path),
            "GET before PUT is missing for {}",
            put.path
        );
    }

    let calendar = puts
        .iter()
        .find(|put| {
            put.header("content-type")
                .is_some_and(|value| value.contains("text/calendar"))
        })
        .unwrap_or_else(|| panic!("no calendar PUT: {puts:?}"));
    assert!(
        includes(&calendar.body, b"BEGIN:VCALENDAR"),
        "calendar body: {}",
        preview(&calendar.body)
    );
    assert!(
        includes(&calendar.body, b"BEGIN:VEVENT"),
        "calendar body has no VEVENT: {}",
        preview(&calendar.body)
    );
    assert!(
        includes(&calendar.body, b"SUMMARY:Test appointment"),
        "calendar body has the wrong summary: {}",
        preview(&calendar.body)
    );
    assert!(
        calendar.path.contains("Calendar"),
        "calendar PUT path: {}",
        calendar.path
    );

    let contact = puts
        .iter()
        .find(|put| {
            put.header("content-type")
                .is_some_and(|value| value.contains("text/vcard"))
        })
        .unwrap_or_else(|| panic!("no contact PUT: {puts:?}"));
    assert!(
        includes(&contact.body, b"BEGIN:VCARD"),
        "contact body: {}",
        preview(&contact.body)
    );
    assert!(
        includes(&contact.body, b"FN:contact name 1"),
        "contact body has the wrong formatted name: {}",
        preview(&contact.body)
    );
    assert!(
        contact.path.contains("Contacts"),
        "contact PUT path: {}",
        contact.path
    );

    assert!(
        puts.iter()
            .all(|put| matches!(put.path.as_str(), path if path.starts_with("/SOGo/dav/"))),
        "unexpected DAV target path: {puts:?}"
    );

    // A repeated run sees existing resources (GET 200) and must not overwrite
    // them with another PUT. A fresh journal makes both items pending again.
    let puts_before = puts.len();
    let (repeat_outcome, _, repeat_journal, repeat_ids) = migrate_fixture(
        &mixed_path,
        imap.port,
        &mut dav_target,
        &calendar_url,
        &contacts_url,
        &work.path().join("repeat.sqlite3"),
        &format!("mock-dav-repeat:{}", dav.port),
    )
    .expect("repeated calendar/contact migration succeeds");
    assert_eq!(
        repeat_outcome.failed, 0,
        "repeat failures: {repeat_outcome:?}"
    );
    assert_eq!(
        dav.puts().len(),
        puts_before,
        "repeat must not overwrite DAV resources"
    );
    for source_id in &repeat_ids {
        let (_, delivery) = repeat_journal
            .describe(source_id)
            .expect("read repeat DAV journal");
        let delivery = delivery.expect("repeat DAV delivery journal entry");
        assert_eq!(delivery.etag.as_deref(), Some("\"mock-etag\""));
    }
}
