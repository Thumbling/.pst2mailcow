# pst2mailcow

**Outlook-PST nach mailcow/SOGo – portabel, nachvollziehbar, wiederaufsetzbar.**

`pst2mailcow` migriert E-Mails, Termine und Kontakte aus einer Microsoft-Outlook-PST-/OST-Datei in ein mailcow-Konto mit SOGo:

- **E-Mail** → IMAP (`APPEND`, inkl. Ordnerstruktur und Flags)
- **Termine** → CalDAV (`text/calendar`, SOGo-Personal-Kalender)
- **Kontakte** → CardDAV (`text/vcard`, vCard 3.0, SOGo-Personal-Adressbuch)

Die Anwendung ist zu 100 % in Rust geschrieben. Es gibt keinen Installer, keine WebView2-Abhängigkeit und keine separate Laufzeitumgebung. Die GUI basiert auf `egui`/`eframe`, die CLI ist dieselbe Engine ohne Fenster.

> **Status v0.1.0:** Der Build ist vollständig, die PST-Lesestrecke wurde gegen öffentliche Test-PSTs geprüft. Die Live-Abnahme gegen einen echten mailcow-/SOGo-Server ist in dieser Build-Umgebung nicht möglich gewesen und bleibt der letzte Freigabeschritt. Details unter [Bekannte Grenzen](#bekannte-grenzen).
>
> **Download:** [Neueste Version herunterladen](https://github.com/Thumbling/.pst2mailcow/releases/latest) – ZIP entpacken und `pst2mailcow.exe` starten. Alternativ liegt die portable GUI als einzelne EXE im Release.

---

## Inhaltsverzeichnis

1. [Funktionsumfang](#funktionsumfang)
2. [Nicht-Ziele](#nicht-ziele)
3. [Sicherheit und Datenfluss](#sicherheit-und-datenfluss)
4. [Voraussetzungen](#voraussetzungen)
5. [Build](#build)
6. [GUI-Schnellstart](#gui-schnellstart)
7. [CLI](#cli)
8. [Konfiguration](#konfiguration)
9. [Ordner- und Zielzuordnung](#ordner--und-zielzuordnung)
10. [Fidelity-Matrix](#fidelity-matrix)
11. [Journal und Fortsetzen](#journal-und-fortsetzen)
12. [Fehlercodes](#fehlercodes)
13. [Tests](#tests)
14. [Bekannte Grenzen](#bekannte-grenzen)
15. [Fehlerbehebung](#fehlerbehebung)
16. [Architektur](#architektur)
17. [Lizenz und Drittanbieter](#lizenz-und-drittanbieter)

---

## Funktionsumfang

### Quelle

- PST und OST im Unicode- und ANSI-Format (Microsoft-PST-Spezifikation).
- Rein lesender Zugriff; die Quelldatei wird nicht verändert.
- Ordnerbaum mit Unterordnern, Elementzahlen und Größen.
- Elementklassifikation über `PR_MESSAGE_CLASS`, mit Fallback direkt aus der Nachricht, wenn die Inhaltstabelle die Klasse nicht mitführt.
- MAPI-Eigenschaften, Empfängertabelle und Anhangstabelle.
- Anhänge mit Daten (by value) und eingebettete Nachrichten (soweit die Bibliothek sie liefert).
- Komprimierter RTF-Body wird entpackt und als Text rekonstruiert, wenn kein Klartext/HTML vorhanden ist.

### Ziel

- IMAP über implizites TLS (Port 993) mit `LOGIN`.
- Automatische Ordneranlage, falls ein Zielordner fehlt.
- `APPEND` mit Flags (`\Seen`, `\Answered`, `\Flagged`, `\Draft`) und internem Datum, sofern der Server es akzeptiert.
- CalDAV/CardDAV gegen SOGo mit Basic Auth und direkten Collection-URLs.
- Deterministische Ressourcennamen aus der UID, damit ein erneuter Lauf keine Dubletten erzeugt.
- Vorhandene Zielressourcen werden nicht überschrieben (Insert-only-Migration).

### Betrieb

- GUI-Assistent in fünf Schritten: Quelle → Ordner → Ziel → Prüfen → Import/Ergebnis.
- CLI mit `scan`, `plan`, `run`, `verify` und Trockenlauf.
- SQLite-Journal mit Zuständen pro Element; ein abgebrochener Lauf wird fortgesetzt.
- Stabile Fehlercodes und ein Report pro Lauf.
- Portable Datenablage neben der EXE, ersatzweise `%LOCALAPPDATA%\pst2mailcow`, zuletzt das Temp-Verzeichnis.
- Deutsche Oberfläche, englische Code-/Doc-Kommentare.

---

## Nicht-Ziele

Diese Punkte sind bewusst nicht Teil von v1:

- Kein Schreiben oder Reparieren von PST-Dateien.
- Keine Migration von Aufgaben, Notizen, Journalen oder Suchordnern.
- Keine SOGo-`VLIST`-Verteilerlisten (vCard-`KIND:group` ist kein SOGo-Äquivalent).
- Keine Kalender-Einladungsemails (iMIP) und kein `METHOD:REQUEST`.
- Keine DAV-Discovery per PROPFIND; die Collection-URLs werden direkt konfiguriert.
- Keine Lösch-, Update- oder Rollback-Operationen im Ziel.
- Kein Server-Agent, kein Hintergrunddienst, keine Cloud.
- Keine Passwortspeicherung; Zugangsdaten leben nur im Prozess oder in der vom Benutzer gewählten Konfigurationsdatei.

---

## Sicherheit und Datenfluss

```
PST (lokal, read-only)
   │
   ├─ outlook-pst ──► normalisiertes MAPI-Modell
   │                        │
   │                        ├─ MIME-Renderer ──► IMAP APPEND (TLS)
   │                        ├─ iCalendar ─────► CalDAV PUT (HTTPS)
   │                        └─ vCard 3.0 ─────► CardDAV PUT (HTTPS)
   │
   └─ Journal (SQLite, lokal): nur Metadaten, keine Nachrichtenkörper
```

- **Keine Telemetrie, kein Netzwerkzugriff außer zu den konfigurierten Zielen.**
- **Keine Zugangsdaten im Journal, in Logs oder im Report.**
- **Keine Nachrichtenkörper im Journal.** Gespeichert werden Quell-ID, Ordner, Ziel, Zustand, UID/ETag und SHA-256 des gerenderten Objekts.
- Die Konfigurationsdatei enthält Passwörter im Klartext, wenn sie für die CLI genutzt wird. Sie muss entsprechend geschützt werden (NTFS-ACL, keine Weitergabe, nicht ins Repository).
- Für SOGo sollte ein **App-Passwort mit DAV-Zugriff** verwendet werden, nicht das Hauptpasswort.
- TLS-Zertifikate werden vom jeweiligen TLS-Stack geprüft. Es gibt keine Option zum Abschalten der Zertifikatsprüfung.

---

## Voraussetzungen

### Zum Ausführen

- Windows 10/11 (x86_64), portabel.
- Keine Installation, kein Installer, kein WebView2, keine VC++-Redistributable bei statisch gelinktem Build.
- OpenGL-fähiger Grafiktreiber für die GUI; die CLI `p2m.exe` benötigt ihn nicht.
- Netzwerkzugriff auf IMAP (993) und HTTPS (443) des Zielservers.

### Zum Bauen

- Rust stable, Edition 2024 (Toolchain siehe `rust-toolchain.toml`).
- Windows: MSVC-Toolchain (Visual Studio Build Tools, „Desktop development with C++“) **oder** MinGW-w64 für den GNU-Target.
- Linux/macOS zum Bauen der CLI und für Tests; die GUI benötigt die üblichen X11/Wayland- und OpenGL-Pakete.

---

## Build

### Linux/macOS (Entwicklung, CLI, Tests)

```bash
rustup toolchain install stable
cargo build --release -p p2m-cli
cargo test --workspace
```

Die CLI liegt unter `target/release/p2m`.

### Windows: portable EXE (MSVC, statische CRT)

```powershell
rustup target add x86_64-pc-windows-msvc
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release -p p2m-app --target x86_64-pc-windows-msvc
```

Ergebnis:

```
target\x86_64-pc-windows-msvc\release\pst2mailcow.exe
```

Diese EXE ist die portable Anwendung. Kopieren Sie sie in einen beschreibbaren Ordner; beim ersten Start entsteht daneben `pst2mailcow-data\` mit dem Journal. Die Unterordner `logs` und `reports` sind für spätere Versionen vorbereitet und bleiben in v0.1.0 leer.

### Windows: GNU-Variante

```powershell
rustup target add x86_64-pc-windows-gnu
cargo build --release -p p2m-app --target x86_64-pc-windows-gnu
```

Der GNU-Build benötigt MinGW-w64. Die GitHub-CI baut und testet auf Linux sowie die portable MSVC-Variante mit statischer CRT unter Windows; der Release-Workflow veröffentlicht diese MSVC-EXE. Die GNU-Variante bleibt ein optionaler lokaler Build.

### Release-Profil

`Cargo.toml` setzt für Release:

- `opt-level = 3`
- `lto = "fat"`
- `codegen-units = 1`
- `panic = "unwind"` (die GUI fängt Fehler ab, statt den Prozess zu beenden)
- `strip = "symbols"`

---

## GUI-Schnellstart

1. `pst2mailcow.exe` starten.
2. **Quelle:** PST/OST auswählen oder in das Fenster ziehen. Die Datei wird nur gelesen.
3. **Ordner:** gewünschte Ordner und Unterordner markieren. Systemordner wie „Sync Issues“, „Aufgaben“ und „Notizen“ sind standardmäßig abgewählt.
4. **Ziel:**
   - IMAP-Host, Port (993), TLS, Benutzer und App-Passwort.
   - SOGo-Basis-URL (z. B. `https://mail.example.de`) und Benutzer. Kalender- und Kontakt-URL werden aus Host und Benutzer automatisch vorbelegt und können überschrieben werden; „SOGo-URLs … erzeugen“ setzt sie neu.
5. **Prüfen:** Anzahl E-Mails/Termine/Kontakte und Datenmenge kontrollieren.
6. **Migration starten.** Der Fortschritt zeigt Ordner, Elementzahl und Hinweise. Das Ergebnis nennt geschriebene, übersprungene und fehlgeschlagene Elemente.
7. Bei Abbruch: Anwendung erneut starten, denselben Lauf konfigurieren; das Journal setzt bereits erledigte Elemente aus.

> Die GUI speichert keine Passwörter. Nach dem Schließen sind sie aus dem Speicher entfernt.

---

## CLI

Die CLI heißt `p2m` (Binary) und nutzt dieselbe Engine wie die GUI.

```bash
p2m --help
```

### Scan (rein lesend)

```bash
p2m scan "C:\Mail\archiv.pst"
p2m scan "C:\Mail\archiv.pst" --json
p2m scan "C:\Mail\archiv.pst" --render
```

`--render` liest jedes unterstützte Element vollständig und rendert es in den Zielformaten, ohne Netzwerkzugriff. Das ist die schnellste Abnahme der PST-Lesestrecke:

```
Render-Prüfung:
  Posteingang [mail] Rechnung → 18234 B, exact, 0 Warnung(en)
  Kalender [appointment] Team-Termin → 642 B, exact, 0 Warnung(en)
  Kontakte [contact] Erika Mustermann → 386 B, exact, 0 Warnung(en)
```

### Plan (Trockenlauf)

```bash
p2m plan --config config.json
```

Zeigt Ziel, Plan-Hash, Anzahl und Ordnerverteilung. Es wird nichts geschrieben.

### Import

```bash
p2m run --config config.json --yes
p2m run --config config.json --yes --limit 25   # Testlauf
```

Ohne `--yes` bleibt `run` ein Trockenlauf. `--limit` begrenzt die Elemente für einen Pilotimport.

### Verify

```bash
p2m verify --config config.json
```

Prüft Journal-Integrität und Zustände des letzten Laufs. Eine inhaltliche Rückprüfung gegen IMAP/DAV erfordert den Zielserver und ist als Hook vorbereitet, aber in v0.1.0 noch nicht als „verifiziert“ aktiviert.

### Exit-Codes

| Code | Bedeutung |
|-----:|-----------|
| 0 | Erfolg |
| 1 | Fehler mit stabilem Fehlercode (siehe Ausgabe) |

---

## Konfiguration

Beispiel: [`config.example.json`](config.example.json)

```json
{
  "source": "C:\\Mail\\archiv.pst",
  "imap": {
    "host": "mail.example.de",
    "port": 993,
    "user": "benutzer@example.de",
    "password": "APP-PASSWORT",
    "tls": true
  },
  "dav": {
    "base_url": "https://mail.example.de",
    "calendar_url": "https://mail.example.de/SOGo/dav/benutzer@example.de/Calendar/personal/",
    "contacts_url": "https://mail.example.de/SOGo/dav/benutzer@example.de/Contacts/personal/",
    "user": "benutzer@example.de",
    "password": "APP-PASSWORT"
  },
  "include": [],
  "exclude": ["Sync Issues", "Aufgaben", "Notizen"],
  "dry_run": false,
  "verify_percent": 0
}
```

| Feld | Bedeutung |
|------|-----------|
| `source` | Pfad zur PST/OST. |
| `imap` | IMAP-Zugang; `tls: true` bedeutet implizites TLS (993). |
| `dav` | SOGo-Basis und die beiden persönlichen Collection-URLs. |
| `include` | Leer = alle nicht-systemischen Ordner. Sonst Präfixliste, z. B. `["Posteingang", "Kunden"]`. |
| `exclude` | Präfixliste, die Vorrang vor `include` hat. |
| `dry_run` | Wird von der CLI ignoriert; `run` ist ohne `--yes` immer trocken. |
| `verify_percent` | Anteil der Elemente, für die der Verify-Hook aufgerufen wird. `0` = aus. |

Die Konfigurationsdatei enthält Klartext-Passwörter. Legen Sie sie außerhalb des Repositories ab und schützen Sie sie mit Dateirechten.

---

## Ordner- und Zielzuordnung

### E-Mail

| PST-Ordner | IMAP-Ziel |
|------------|-----------|
| `Posteingang` / `Inbox` | `INBOX` |
| `Gesendete Elemente` / `Sent Items` | `Sent` |
| `Entwürfe` / `Drafts` | `Drafts` |
| `Gelöschte Elemente` / `Deleted Items` | `Trash` |
| `Junk-E-Mail` / `Junk Email` | `Junk` |
| `Archiv` / `Archive` | `Archives` |
| `Kunden/Acme` | `Kunden.Acme` |
| `Posteingang/Projekte` | `INBOX.Projekte` |

Dovecot in mailcow verwendet `.` als Hierarchietrenner; die Zuordnung berücksichtigt das. Nicht-ASCII-Ordnernamen werden als **modifiziertes UTF-7** (RFC 3501) kodiert.

### Termine und Kontakte

Alle Elemente mit Klasse `IPM.Appointment` gehen an `dav.calendar_url`, alle `IPM.Contact` an `dav.contacts_url`. Die Ordnerstruktur der PST wird für Termine/Kontakte nicht nachgebildet, weil SOGo persönliche Kalender/Adressbücher als flache Collections führt.

### Flags

- `\Seen` aus `PR_MESSAGE_FLAGS & 1`
- `\Draft` aus `PR_MESSAGE_FLAGS & 8`
- `\Answered` aus `PR_LAST_VERB_EXECUTED` (102/103)
- `\Flagged` aus `PR_FLAG_STATUS` bzw. `PR_FLAG_REQUEST`
- Kategorien werden als IMAP-Keywords übernommen, sofern der Server sie akzeptiert.
- `\Deleted` wird **nie** gesetzt.

---

## Fidelity-Matrix

| Objekt | Behandlung | Fidelity |
|--------|------------|----------|
| E-Mail mit Text/HTML | eigener MIME-Renderer, UTF-8, Quoted-Printable/Base64 | `exact` |
| E-Mail nur mit RTF | RTF entpackt, Text rekonstruiert | `reconstructed` |
| E-Mail ohne Empfängeradresse | Header bleiben gültig, Warnung | `degraded` |
| By-Value-Anhang | Base64, Dateiname, MIME-Typ, Content-ID | `exact` |
| Eingebettete Nachricht | `message/rfc822`, sofern `PR_ATTACH_METHOD` lesbar | `converted` |
| TNEF (`winmail.dat`) | wird als Anhang erhalten, nicht entpackt | `degraded` |
| Termin (Einzel) | UTC-`DTSTART`/`DTEND`, Beschreibung, Ort, Organisator, Teilnehmer, Alarm | `exact`/`converted` |
| Termin (Serie) | RRULE aus MS-OXOCAL, EXDATE für gelöschte Vorkommen | `converted` |
| Termin-Ausnahmen | nicht als Overrides übernommen, Warnung | `degraded` |
| Ganztagstermin | `VALUE=DATE`, exklusives `DTEND` | `converted` |
| Kontakt | vCard 3.0, FN/N/EMAIL/TEL/ADR/ORG/TITLE/NOTE/BDAY | `exact` |
| Verteilerliste | nicht importiert (SOGo-VLIST nötig) | `unsupported` |
| Aufgabe/Notiz | nicht importiert | `unsupported` |

Die Fidelity steht in jedem gerenderten Objekt als `X-P2M-FIDELITY` und im Report.

### Zeitzonen

PST-Termine werden als UTC gerendert. Das erhält den absoluten Zeitpunkt, aber nicht die ursprüngliche Windows-Zeitzonen-ID. Bei Serien über Sommerzeitgrenzen kann die lokale Wandzeit dadurch abweichen. Die Ausgabe trägt `X-WR-TIMEZONE:UTC` und eine Warnung (`CAL-403`), wenn eine Serie betroffen ist.

### Wiederholungen

Der Decoder liest das `AppointmentRecurrencePattern`-BLOB nach MS-OXOCAL:

- täglich, wöchentlich, monatlich (Tag/Monatsende/n-ter Wochentag), jährlich
- `COUNT`, `UNTIL`, „nie endend“
- gelöschte Instanzen als `EXDATE`
- geänderte Instanzen werden erkannt, aber nicht als Overrides gerendert (`CAL-404`)

Hijri-Muster und nicht-gregorianische Kalendertypen werden mit `CAL-402` abgelehnt und degradation markiert.

---

## Journal und Fortsetzen

Das Journal liegt standardmäßig in:

```
pst2mailcow-data\journal.sqlite3
```

Eigenschaften:

- SQLite mit `journal_mode=WAL` und `synchronous=FULL`.
- Tabellen `runs`, `items`, `deliveries`.
- Ein Lauf wird über Quellpfad, Quell-Hash und Ziel-Fingerabdruck (IMAP-Host/Port/Benutzer, DAV-Benutzer und Collection-URLs) erkannt. Ein anderes Ziel startet bewusst einen neuen Lauf.
- Nicht beendete Läufe werden beim nächsten `run` fortgesetzt. Ein Lauf mit Fehlern oder mit `--limit` bleibt offen, damit erfolgreiche Elemente nicht erneut geschrieben werden.
- Nur ein vollständig erfolgreicher Lauf wird als beendet markiert.
- Zustände: `pending`, `done`, `verified`, `skipped`, `failed`, `unknown`.
- `deliveries` speichert UIDVALIDITY/UID (IMAP) bzw. ETag (DAV) und den SHA-256 des gerenderten Objekts.
- Ein `integrity_check` läuft vor jedem Import.

Ein Element gilt nach erfolgreichem APPEND/PUT als `done`. `verified` wird nur gesetzt, wenn der Verify-Hook tatsächlich eine positive Rückmeldung liefert; in v0.1.0 ist das standardmäßig aus.

---

## Fehlercodes

Die Codes sind stabil und werden nicht umnummeriert.

| Code | Bedeutung | Wiederholbar |
|------|-----------|:---:|
| `PST-101` | PST/OST gesperrt oder nicht lesbar | nein |
| `PST-102` | Datei ist keine PST/OST | nein |
| `PST-103` | beschädigte Struktur | nein |
| `PST-104` | Passwortgeschützt | nein |
| `PST-201` | Ordnerzyklus | nein |
| `PST-202` | Element nicht lesbar | ja |
| `MIME-301` | Header-Injection abgewehrt | nein |
| `MIME-302` | RTF nicht entpackbar | ja |
| `MIME-303` | Anhang zu groß | nein |
| `CAL-401` | inkonsistente Wiederholung | ja |
| `CAL-402` | Hijri/nicht unterstütztes Muster | nein |
| `CAL-403` | Zeitzone unbekannt/UTC-Ersatz | ja |
| `CAL-404` | Ausnahme ohne Original | ja |
| `VCF-501` | Kontakt ohne FN | nein |
| `VCF-503` | VLIST nicht unterstützt | nein |
| `IMAP-601` | Authentifizierung fehlgeschlagen | nein |
| `IMAP-602` | Quota überschritten | nein |
| `IMAP-603` | Ordnerfehler | nein |
| `IMAP-604` | APPEND abgelehnt | ja |
| `IMAP-605` | Verbindung verloren | ja |
| `DAV-701` | DAV-Authentifizierung | nein |
| `DAV-703` | DAV-Zugriff verweigert | nein |
| `DAV-704` | UID-Konflikt | nein |
| `DAV-705` | ETag-Konflikt | ja |
| `DAV-707` | Ressource zu groß | nein |
| `ENG-801` | Journalfehler | nein |
| `ENG-804` | unerwarteter Zustand | nein |
| `IO-901` | Datenordner nicht beschreibbar | nein |
| `IO-902` | Datenträger voll | ja |
| `CFG-001` | Konfiguration ungültig | nein |

---

## Tests

```bash
cargo test --workspace
```

Aktuell enthalten:

- **Core:** Ordnerauswahl, Zielzuordnung, Plan-Hash, Journal-Zustände, Resume inkl. getrenntem Ziel-Fingerabdruck.
- **Formats:** MIME-Header/Body/Anhang, Quoted-Printable, RFC-2047-Kurzwörter, Anzeigenamen-Quoting, vCard 3.0, Verteilergrenze, iCalendar inkl. wöchentlicher RRULE.
- **Targets:** modifiziertes UTF-7.
- **GUI:** Kontrastmatrix aller Textfarb-Rollen gegen die tatsächlichen Flächen (mindestens 4.5:1, inklusive Schwarz-auf-Dunkel-Gegenprobe), Kontrast der tatsächlich gezeichneten Text-Shapes, automatische SOGo-URL-Vorbelegung, headless PST → Ordner → Ziel → Plan mit echter PST-Fixture, klickbare Ordnerauswahl, sichtbare Navigation bei 120 Ordnern, feste Fußleisten bei kleinen Fenstern und ein sichtbarer Startfehler im Report statt eines hängenden Ablaufs.
- **End-to-End:** echte Engine, echter IMAP-Client und echter DAV-Client gegen lokale Mock-Server; eine Mail wird per `APPEND` geschrieben, Termin und Kontakt werden per `PUT` als iCalendar/vCard übertragen.

Aktuell: 5 Tests im Core, 10 in den Formaten, 1 in den Targets, 13 in der GUI und 1 End-to-End-Test (30 gesamt).

Zusätzlich wurde die PST-Lesestrecke manuell gegen öffentliche, redistributable Fixtures geprüft:

```bash
p2m scan fixtures/alpha-beta-gamma-delta.pst --render
p2m scan fixtures/contacts.pst --render
p2m scan fixtures/javalibpst-dist-list.pst --render
```

Für die automatisierten Tests liegen zwei geprüfte Binär-Fixtures im Repository:

- `crates/p2m-app/tests/fixtures/migration-sample.pst` aus dem `pypstreader`-Fixture-Korpus (`javalibpst-dist-list.pst`, MIT/Apache-2.0), SHA-256 `c86841da106036b5abe5a2141dc7644cbb2bf8b504873515eb35a2efeb8c28ac`.
- `crates/p2m-app/tests/fixtures/mail-sample.pst` aus demselben Korpus (`pstsdk-sample2.pst`, MIT/Apache-2.0), SHA-256 `587a1ae2785eb218d7d42a98d43ded546aa72670908269d7b3ab25a711a91871`.

Weitere PSTs sind **nicht** im Repository, weil ihre Herkunft/Lizenz je Datei geprüft werden muss. Die zusätzlich manuell geprüften öffentlichen Fixtures stammen aus:

- `outlook-pst` (MIT), `Empty.pst`
- `pypstreader`-Fixture-Korpus (MIT/Apache-2.0), u. a. `pstsdk-test_unicode.pst`, `pstsdk-sample1.pst`, `pstsdk-sample2.pst`, `javalibpst-dist-list.pst`
- `pst-viewer`-Samples (Apache-2.0), u. a. `alpha-beta-gamma-delta.pst`, `contacts.pst`

Die CI führt keine Live-IMAP-/DAV-Tests gegen einen echten Server aus. Der End-to-End-Test verwendet stattdessen lokale Mock-Server und benötigt kein mailcow/SOGo. Die CI prüft Formatierung, Workspace-Tests, den Linux-Build und den portablen Windows-MSVC-Build (`pst2mailcow.exe`, `p2m.exe`). Der Release-Workflow erzeugt bei einem `v*`-Tag ein ZIP mit beiden EXEs, README, Beispielkonfiguration und Lizenzen sowie die GUI als einzelne EXE und eine `SHA256SUMS.txt`.

---

## Bekannte Grenzen

Diese Punkte sind bewusst offen und vor einem Produktiveinsatz zu adressieren:

1. **Keine Live-Abnahme in dieser Umgebung.** Es stand kein mailcow/SOGo-Server und kein echtes Postfach zur Verfügung. Die Protokolladapter sind implementiert und werden im End-to-End-Test gegen lokale Mock-Server geprüft, aber nicht gegen einen echten Server verifiziert.
2. **Windows-Build und GUI-Prüfung:** Der portable MSVC-Build mit statischer CRT wurde lokal gebaut; die GUI wurde headless über echte egui-Frames (Kontrast, Layout, Ablauf) geprüft. Ein Start des Fensters auf einem echten Desktop, eine visuelle Abnahme auf mehreren DPI-Stufen und ein Test auf einem frischen Windows-Rechner stehen noch aus. Die CI reproduziert den portablen MSVC-Build.
3. **Eingebettete Nachrichten** können fehlschlagen, wenn `PR_ATTACH_METHOD` in der Anhangstabelle/dem Anhangsobjekt fehlt (in Testfixtures beobachtet). Die äußere Nachricht wird dann ohne diesen Anhang geschrieben; der Report enthält eine Warnung.
4. **ANSI-PST:** `String8` wird als CP1252 interpretiert. Andere Codepages (z. B. Kyrillisch, Japanisch) werden nicht korrekt dekodiert.
5. **Zeitzonen:** Zeitgebundene Termine werden als UTC mit `Z` geschrieben; eine `VTIMEZONE` wird nicht erzeugt. Ganztagstermine werden als lokales Datum der Systemzeitzone ausgegeben. Serien über DST-Grenzen und PSTs aus einer anderen Zeitzone können abweichen.
6. **Kalender-Ausnahmen:** geänderte Instanzen werden nicht als Overrides gerendert.
7. **DAV:** Insert-only, kein PROPFIND, kein Update, kein Delete, keine VLIST-Verteiler.
8. **IMAP-Verifikation:** Der Hook ist vorhanden, aber die inhaltliche Rückprüfung ist nicht aktiv. `verify_percent` führt derzeit zu keiner `verified`-Markierung.
9. **SOGo-URLs** müssen korrekt konfiguriert werden; eine automatische Discovery findet nicht statt.
10. **Große PSTs:** Der Scan öffnet Nachrichten für die Klassifikation, wenn die Inhaltstabelle `PR_MESSAGE_CLASS` nicht mitführt. Das ist korrekt, aber langsamer als eine reine Tabellenauswertung.
11. **Absturzfenster:** Bricht der Prozess genau zwischen erfolgreichem APPEND/PUT und dem Journal-Commit ab, kann ein Element beim nächsten Lauf erneut geschrieben werden. DAV verhindert dabei kein Überschreiben (Insert-only), aber eine Dublette ist in diesem schmalen Fenster möglich.

---

## Fehlerbehebung

### „Keine PST/OST-Datei“

- Datei ist eine Outlook-`.msg` (kein PST) oder ein beschädigtes Archiv.
- Datei ist passwortgeschützt (`PST-104`).
- Datei wird von Outlook exklusiv gesperrt: Outlook schließen und erneut versuchen.

### IMAP `IMAP-601`

- App-Passwort statt Hauptpasswort verwenden.
- Benutzer ist die vollständige E-Mail-Adresse.
- Port 993 und TLS aktiviert.
- Serverzertifikat prüfen; keine Option zum Deaktivieren der Prüfung.

### DAV `DAV-701`/`DAV-703`

- App-Passwort muss DAV-Zugriff haben.
- URLs exakt prüfen: `/SOGo/dav/<email>/Calendar/personal/` bzw. `/Contacts/personal/`.
- Kein URL-Encoding des `@` in der SOGo-Benutzerkomponente nötig; die App kodiert nur den Ressourcennamen.

### „Ordner konnte nicht angelegt werden“

- Der Zielaccount darf keine Ordner anlegen (Mailbox-Quota oder Rechte).
- Ordnername enthält ein für den Server ungültiges Zeichen.
- Bei Dovecot ist `.` der Trenner; die App mappingt `/` bereits auf `.`.

### Import hängt oder bricht ab

- Journal prüfen: `p2m verify --config config.json`.
- Datenordner öffnen und `journal.sqlite3` sichern.
- Erneut `p2m run --config config.json --yes`; der Lauf wird fortgesetzt.
- Bei `IO-902` Speicherplatz prüfen.

### GUI startet nicht

- Windows 10/11 x86_64 erforderlich.
- **SmartScreen:** Die EXE ist nicht signiert. Windows kann „Windows hat den Start dieser App verhindert“ anzeigen; über „Weitere Informationen“ → „Trotzdem ausführen“ starten.
- Bei MSVC-Build ohne statische CRT: Visual C++ Redistributable installieren **oder** mit `RUSTFLAGS="-C target-feature=+crt-static"` neu bauen.
- **Grafiktreiber:** Die GUI benötigt OpenGL. In VMs oder RDP-Sitzungen ohne GPU-Treiber ggf. einen aktuellen Treiber installieren oder die CLI `p2m.exe` aus dem ZIP verwenden.
- Release-Builds haben kein Konsolenfenster. Bei Startproblemen die Windows-Ereignisanzeige prüfen oder einen Debug-Build aus einer Konsole starten.

---

## Architektur

```
crates/
  p2m-core/      Domänenmodell, Fehlercodes, Konfiguration, Journal, Engine, Plan
  p2m-pst/       PST-Leser (outlook-pst), MAPI-Extraktion, Anhänge
  p2m-formats/   MIME, iCalendar (MS-OXOCAL), vCard 3.0
  p2m-targets/   IMAP (io-imap), CalDAV/CardDAV (ureq)
  p2m-cli/       Headless-CLI `p2m`
  p2m-app/       egui/eframe-Wizard `pst2mailcow`
```

### Engine

Die Engine ist netzwerk- und formatfrei. Sie kennt nur Trait-Objekte:

- `ItemSource` liest ein `MapiItem` aus der Quelle.
- `Renderer` erzeugt `Rendered` (Bytes, Content-Type, Fidelity, Warnungen, Ressourcenname).
- `MailSink` und `DavSink` schreiben in die Ziele.
- `Journal` protokolliert Zustände und Deliveries.

Dadurch sind CLI und GUI identisch, und die Engine ist ohne Server testbar.

### PST-Zugriff

`outlook-pst` stellt einen objekt-sicheren `Store` bereit, aber die Anhangsdaten sind nur über die konkreten Typen `UnicodeMessage`/`AnsiMessage` erreichbar. Der Leser hält deshalb den konkreten Store und öffnet Nachrichten über die konkreten Reader. Die Anhang-Row-ID der Anhangstabelle ist die NID des Anhangsobjekts (Typ `0x05`), nicht `PR_ATTACH_NUM`.

### MIME

Eigener Renderer statt `mail-parser`, damit Header-Injection, Bcc-Leaks und nicht-deterministische Message-IDs kontrollierbar sind. Bcc wird nie in den gespeicherten Header geschrieben.

### DAV

Direkte Collection-URLs, Basic Auth, deterministische Ressourcennamen. Vor dem PUT wird per GET geprüft, ob die Ressource bereits existiert; wenn ja, wird sie nicht überschrieben. Das macht den Import idempotent, ohne auf SOGo-spezifische `If-None-Match`-Semantik zu vertrauen.

---

## Lizenz und Drittanbieter

Der Quellcode steht unter **MIT OR Apache-2.0**. Siehe [`LICENSE-MIT`](LICENSE-MIT) und [`LICENSE-APACHE`](LICENSE-APACHE).

Wichtige direkte Abhängigkeiten:

| Crate | Zweck | Lizenz |
|-------|-------|--------|
| `outlook-pst` | PST/OST lesen | MIT |
| `eframe` / `egui` | GUI | MIT OR Apache-2.0 |
| `io-imap` | IMAP | MIT OR Apache-2.0 |
| `ureq` | HTTPS/DAV | MIT OR Apache-2.0 |
| `rusqlite` (bundled SQLite) | Journal | MIT; SQLite gemeinfrei |
| `rfd` | Dateidialog | MIT |
| `compressed-rtf` | RTF entpacken | MIT OR Apache-2.0 |
| `jiff` | Zeit/Datum | Unlicense OR MIT |
| `serde` / `serde_json` | Konfiguration/JSON | MIT OR Apache-2.0 |
| `sha2` / `hex` | Prüfsummen | MIT OR Apache-2.0 |
| `base64` | MIME/DAV | MIT OR Apache-2.0 |

Die vollständige transitive Liste erzeugt:

```bash
cargo install cargo-license
cargo license
```

---

## Danksagung

- Microsoft für die öffentliche PST-/MAPI-Spezifikation.
- Den Maintainern von `outlook-pst`, `io-imap`, `egui`/`eframe` und `ureq`.
- Den öffentlichen PST-Fixture-Sammlungen, die eine Prüfung ohne echte Postfächer ermöglichen.
