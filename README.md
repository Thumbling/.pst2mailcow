# pst2mailcow

**Outlook-PST nach mailcow/SOGo – portabel, nachvollziehbar, wiederaufsetzbar.**

`pst2mailcow` migriert E-Mails, Termine und Kontakte aus einer Microsoft-Outlook-PST-/OST-Datei in ein mailcow-Konto mit SOGo:

- **E-Mail** → IMAP (`APPEND`, inkl. Ordnerstruktur und Flags)
- **Termine** → CalDAV (`text/calendar`, SOGo-Personal-Kalender)
- **Kontakte** → CardDAV (`text/vcard`, vCard 3.0, SOGo-Personal-Adressbuch)

Die Anwendung ist vollständig in Rust geschrieben. Es gibt keinen Installer, keine WebView2-Abhängigkeit und keine separate Laufzeitumgebung. Die GUI basiert auf `egui`/`eframe`; die CLI nutzt dieselbe Engine ohne Fenster.

> **Stand:** Der aktuelle Stand enthält den PST-202-Fix für Elemente ohne Sub-Node-Tree und die automatische Ableitung der SOGo-Collection-URLs. Das letzte veröffentlichte Release ist **v0.1.0**; die Änderungen seit diesem Release sind noch nicht als neues Release veröffentlicht.
>
> **Letztes Release:** [v0.1.0 herunterladen](https://github.com/Thumbling/.pst2mailcow/releases/latest) – ZIP entpacken und `pst2mailcow.exe` starten. Alternativ liegt die portable GUI als einzelne EXE im Release.
>
> **Changelog:** [CHANGELOG.md](CHANGELOG.md)

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/01-quelle.png" alt="Quelldatei wählen"><br><sub>Quelle: PST/OST auswählen und einlesen</sub></td>
    <td width="50%"><img src="docs/screenshots/02-ordner.png" alt="Ordner auswählen"><br><sub>Ordner: gewünschte Ordner markieren</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/03-ziel.png" alt="Zielkonto konfigurieren"><br><sub>Ziel: IMAP und SOGo/DAV einrichten</sub></td>
    <td width="50%"><img src="docs/screenshots/04-pruefen.png" alt="Plan prüfen"><br><sub>Prüfen: Umfang kontrollieren und Migration starten</sub></td>
  </tr>
</table>

<sub>Screenshots mit Beispieldaten. Im Ziel-Screenshot sind eigene Beispiel-URLs eingetragen; seit dem aktuellen Stand werden die SOGo-URLs aus Basis und Benutzer erzeugt und können weiterhin manuell überschrieben werden. Die tatsächlichen Ordner und Elementzahlen hängen von der PST-Datei ab.</sub>

---

## Inhaltsverzeichnis

1. [Funktionsumfang](#funktionsumfang)
2. [Änderungen seit v0.1.0](#änderungen-seit-v010)
3. [Nicht-Ziele](#nicht-ziele)
4. [Sicherheit und Datenfluss](#sicherheit-und-datenfluss)
5. [Voraussetzungen](#voraussetzungen)
6. [Portable Nutzung und Datenordner](#portable-nutzung-und-datenordner)
7. [Build](#build)
8. [GUI-Schnellstart](#gui-schnellstart)
9. [CLI](#cli)
10. [Konfiguration](#konfiguration)
11. [Ordner- und Zielzuordnung](#ordner--und-zielzuordnung)
12. [Fidelity-Matrix](#fidelity-matrix)
13. [Journal und Fortsetzen](#journal-und-fortsetzen)
14. [Fehlercodes](#fehlercodes)
15. [Tests](#tests)
16. [Fehlerbehebung](#fehlerbehebung)
17. [Architektur](#architektur)
18. [Releases und CI](#releases-und-ci)
19. [Lizenz und Drittanbieter](#lizenz-und-drittanbieter)

---

## Funktionsumfang

### Quelle

- PST und OST im Unicode- und ANSI-Format (Microsoft-PST-Spezifikation).
- Rein lesender Zugriff; die Quelldatei wird nicht verändert.
- Ordnerbaum mit Unterordnern, Elementzahlen und Größen.
- Elementklassifikation über `PR_MESSAGE_CLASS`, mit Fallback direkt aus der Nachricht, wenn die Inhaltstabelle die Klasse nicht mitführt.
- MAPI-Eigenschaften, Empfängertabelle und Anhangstabelle.
- Anhänge mit Daten (by value) und eingebettete Nachrichten, soweit die Bibliothek sie liefert.
- Komprimierter RTF-Body wird entpackt und als Text rekonstruiert, wenn kein Klartext/HTML vorhanden ist.
- Elementbezogene Lesefehler stoppen den Lauf nicht: fehlende Nachrichtenknoten werden als `PST-202` gemeldet, die übrigen Elemente laufen weiter.
- Elemente ohne Sub-Node-Tree (`bidSub = 0`, insbesondere Termine ohne Teilnehmer oder Anhänge) werden mit leerer Empfänger-/Anhangsliste geöffnet.

### Ziel

- IMAP über implizites TLS (Port 993) mit `LOGIN`.
- Automatische Ordneranlage, falls ein Zielordner fehlt.
- `APPEND` mit Flags (`\Seen`, `\Answered`, `\Flagged`, `\Draft`) und internem Datum, sofern der Server es akzeptiert.
- CalDAV/CardDAV gegen SOGo mit Basic Auth.
- Persönliche Collection-URLs werden aus SOGo-Basis und Benutzer abgeleitet; manuell gesetzte URLs haben Vorrang.
- Deterministische Ressourcennamen aus der UID, damit ein erneuter Lauf keine Dubletten erzeugt.
- Vorhandene Zielressourcen werden nicht überschrieben (Insert-only-Migration).

### Betrieb

- GUI-Assistent mit sechs Schritten: Quelle → Ordner → Ziel → Prüfen → Import → Ergebnis.
- CLI mit `scan`, `plan`, `run`, `verify` und Trockenlauf.
- SQLite-Journal mit Zuständen pro Element; ein abgebrochener Lauf wird fortgesetzt.
- Stabile Fehlercodes und eine Ergebnisanzeige pro Lauf.
- Portable Datenablage neben der EXE, ersatzweise `%LOCALAPPDATA%\pst2mailcow`, zuletzt das Temp-Verzeichnis.
- Deutsche Oberfläche, englische Code- und Doc-Kommentare.

---

## Änderungen seit v0.1.0

- **PST-202:** Ein fehlender Nachrichtenknoten wird als Elementfehler behandelt, nicht als struktureller PST-Schaden. Der Lauf schreibt die übrigen Elemente weiter und kann fehlerhafte Elemente beim nächsten Lauf erneut versuchen.
- **Termine ohne Sub-Node-Tree:** Der lokale `outlook-pst`-Patch öffnet Nachrichten mit `bidSub = 0` mit leerer Empfänger-/Anhangsliste; ein sieben Termine umfassendes Fixture deckt den Fall im Reader und im E2E-Test ab.
- **Scan-Hinweise:** Kann die PST weniger Elemente liefern als angekündigt oder Elemente nicht öffnen, erscheint ein Hinweis in GUI und CLI statt eines stillen Überspringens.
- **SOGo-URLs:** GUI und CLI erzeugen fehlende Kalender-/Kontakt-URLs aus `base_url` und `user`. Die GUI aktualisiert die URLs live, wenn Basis oder Benutzer geändert werden. Eigene URLs bleiben erhalten; „SOGo-URLs neu erzeugen“ stellt die automatische Ableitung wieder her.
- **Basis-URL-Varianten:** `https://mail.example.de`, `https://mail.example.de/SOGo`, `/SOGo/dav` und Reverse-Proxy-Prefixe wie `/mail` führen ohne doppelte `/SOGo`-Segmente zu denselben persönlichen Collections.
- **Dateisperre:** Eine gesperrte oder nicht lesbare Quelle wird als `PST-101` gemeldet; eine fehlende Datei wird nicht mehr als Strukturschaden ausgegeben.
- **Dokumentation:** README, Konfigurationsbeispiel, Drittanbieterhinweise und Changelog beschreiben den aktuellen Stand. Die 55 automatisierten Tests sind weiterhin grün.

---

## Nicht-Ziele

Diese Punkte sind bewusst nicht Teil von v0.1.0:

- Kein Schreiben oder Reparieren von PST-Dateien.
- Keine Migration von Aufgaben, Notizen, Journalen oder Suchordnern.
- Keine SOGo-`VLIST`-Verteilerlisten (vCard-`KIND:group` ist kein SOGo-Äquivalent).
- Keine Kalender-Einladungsemails (iMIP) und kein `METHOD:REQUEST`.
- Keine DAV-Discovery per PROPFIND; die persönlichen Collection-URLs werden aus SOGo-Basis und Benutzer abgeleitet.
- Keine Lösch-, Update- oder Rollback-Operationen im Ziel.
- Kein Server-Agent, kein Hintergrunddienst, keine Cloud.
- Keine Passwortspeicherung; Zugangsdaten leben nur im Prozess oder in der vom Benutzer gewählten Konfigurationsdatei.

---

## Sicherheit und Datenfluss

```text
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
- **Keine Zugangsdaten im Journal, in Logs oder in der Ergebnisanzeige.**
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

## Portable Nutzung und Datenordner

1. Release-ZIP entpacken oder die einzelne `pst2mailcow.exe` herunterladen.
2. Die EXE in einen beschreibbaren Ordner legen und starten.
3. Beim ersten Start entsteht daneben `pst2mailcow-data\` mit dem Journal. Ist der Ordner nicht beschreibbar, verwendet die App `%LOCALAPPDATA%\pst2mailcow`, danach das Temp-Verzeichnis.

Im lokalen Arbeitsstand dieses Repositories liegt der portable Build unter `program\pst2mailcow.exe`; dieser Ordner ist nicht versioniert. Das Release-ZIP legt die EXE direkt ins Hauptverzeichnis.

Der Datenordner enthält:

| Pfad | Inhalt |
|------|--------|
| `journal.sqlite3` | Fortschritt und Zustände der Migration |
| `logs\` | für Laufzeit-Logs vorbereitet, derzeit leer |
| `reports\` | für Dateireporte vorbereitet, derzeit leer |
| `tmp\` | temporäre Dateien |

Den Datenordner beim Verschieben oder Sichern mitnehmen. Er enthält den Fortschritt abgebrochener Migrationen und ist die einzige lokale Zustandsquelle.

---

## Build

### Linux/macOS (Entwicklung, CLI, Tests)

```bash
rustup toolchain install stable
cargo build --release --locked -p p2m-cli
cargo test --workspace --locked
```

Die CLI liegt unter `target/release/p2m`.

### Windows: portable EXE (MSVC, statische CRT)

```powershell
rustup target add x86_64-pc-windows-msvc
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release --locked -p p2m-app --target x86_64-pc-windows-msvc
cargo build --release --locked -p p2m-cli --target x86_64-pc-windows-msvc
```

Ergebnis:

```text
target\x86_64-pc-windows-msvc\release\pst2mailcow.exe
target\x86_64-pc-windows-msvc\release\p2m.exe
```

Diese EXE ist die portable Anwendung. Kopieren Sie sie in einen beschreibbaren Ordner; beim ersten Start entsteht daneben `pst2mailcow-data\` mit dem Journal.

### Windows: GNU-Variante

```powershell
rustup target add x86_64-pc-windows-gnu
cargo build --release --locked -p p2m-app --target x86_64-pc-windows-gnu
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

> **Hinweis zur lokalen Arbeitskopie:** In diesem Repository liegt der portable Build unter `program\pst2mailcow.exe`; das Release-ZIP legt die EXE direkt ins Hauptverzeichnis.

1. `pst2mailcow.exe` starten.
2. **Quelle:** PST/OST auswählen oder in das Fenster ziehen. Die Datei wird nur gelesen.
3. **Ordner:** gewünschte Ordner und Unterordner markieren. Systemordner wie „Sync Issues“, „Aufgaben“ und „Notizen“ sind standardmäßig abgewählt.
4. **Ziel:**
   - IMAP-Host, Port (993), TLS, Benutzer und App-Passwort.
   - SOGo-Basis-URL (z. B. `https://mail.example.de` oder `https://mail.example.de/SOGo`) und Benutzer. Kalender- und Kontakt-URL werden daraus **live** erzeugt und folgen Änderungen an Basis oder Benutzer. Eigene URL-Eingaben bleiben erhalten; „SOGo-URLs neu erzeugen“ schaltet zurück auf automatisch. Ein bereits vorhandenes `/SOGo` in der Basis wird nicht doppelt angehängt.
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

```text
Render-Prüfung:
  Posteingang [mail] Rechnung → 18234 B, exact, 0 Warnung(en)
  Kalender [appointment] Team-Termin → 642 B, exact, 0 Warnung(en)
  Kontakte [contact] Erika Mustermann → 386 B, exact, 0 Warnung(en)
```

### Plan (Trockenlauf)

```bash
p2m plan --config config.json
```

Zeigt Ziel, Plan-Hash, Anzahl und Ordnerverteilung. Es wird nichts geschrieben. Fehlende `dav.calendar_url` und `dav.contacts_url` werden beim Laden aus `dav.base_url` und `dav.user` erzeugt.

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
| `dav` | SOGo-Zugang. `base_url` und `user` genügen; die persönlichen Collection-URLs werden daraus erzeugt. |
| `dav.calendar_url` / `dav.contacts_url` | Optional. Explizit gesetzte URLs haben Vorrang und werden nicht überschrieben. |
| `include` | Leer = alle nicht-systemischen Ordner. Sonst Präfixliste, z. B. `["Posteingang", "Kunden"]`. |
| `exclude` | Präfixliste, die Vorrang vor `include` hat. |
| `dry_run` | Wird von der CLI ignoriert; `run` ist ohne `--yes` immer trocken. |
| `verify_percent` | Anteil der Elemente, für die der Verify-Hook aufgerufen wird. `0` = aus. Fehlt das Feld, verwendet die CLI 5; das Beispiel setzt bewusst 0. |

Die Konfigurationsdatei enthält Klartext-Passwörter. Legen Sie sie außerhalb des Repositories ab und schützen Sie sie mit Dateirechten.

### SOGo-URL-Ableitung

Die automatische Ableitung akzeptiert:

| Eingabe | Ergebnis für den Kalender |
|---------|---------------------------|
| `https://mail.example.de` | `https://mail.example.de/SOGo/dav/<user>/Calendar/personal/` |
| `https://mail.example.de/SOGo` | dasselbe Ziel, ohne doppeltes `/SOGo` |
| `https://mail.example.de/SOGo/dav` | dasselbe Ziel |
| `https://mail.example.de/mail` | `https://mail.example.de/mail/SOGo/dav/<user>/Calendar/personal/` |
| `mail.example.de/mail` | wie oben, Schema wird zu `https://` ergänzt |

Das Kontaktziel entsteht analog mit `Contacts` statt `Calendar`. Ein `@` im Benutzer bleibt im Pfad erhalten; nur der Ressourcenname wird URL-kodiert. Eine Basis-URL mit eingebetteten Zugangsdaten wird abgelehnt.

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

Die Fidelity steht in jedem gerenderten Objekt als `X-P2M-FIDELITY` und in der Ergebnisanzeige.

### Zeitzonen

PST-Termine werden als UTC gerendert. Das erhält den absoluten Zeitpunkt, aber nicht die ursprüngliche Windows-Zeitzonen-ID. Bei Serien über Sommerzeitgrenzen kann die lokale Wandzeit dadurch abweichen. Die Ausgabe trägt `X-WR-TIMEZONE:UTC` und eine Warnung (`CAL-403`), wenn eine Serie betroffen ist.

### Wiederholungen

Der Decoder liest das `AppointmentRecurrencePattern`-BLOB nach MS-OXOCAL:

- täglich, wöchentlich, monatlich (Tag/Monatsende/n-ter Wochentag), jährlich
- `COUNT`, `UNTIL`, „nie endend“
- gelöschte Instanzen als `EXDATE`
- geänderte Instanzen werden erkannt, aber nicht als Overrides gerendert (`CAL-404`)

Hijri-Muster und nicht-gregorianische Kalendertypen werden mit `CAL-402` abgelehnt und als degradiert markiert.

---

## Journal und Fortsetzen

Das Journal liegt standardmäßig in:

```text
pst2mailcow-data\journal.sqlite3
```

Eigenschaften:

- SQLite mit `journal_mode=WAL` und `synchronous=FULL`.
- Tabellen `runs`, `items`, `deliveries`.
- Ein Lauf wird über Quellpfad, Quell-Hash und Ziel-Fingerabdruck (IMAP-Host/Port/Benutzer, DAV-Benutzer und Collection-URLs) erkannt. Ein anderes Ziel startet bewusst einen neuen Lauf.
- Nicht beendete Läufe werden beim nächsten `run` fortgesetzt. Ein Lauf mit Fehlern oder mit `--limit` bleibt offen, damit erfolgreiche Elemente nicht erneut geschrieben werden.
- Zustände: `pending`, `done`, `verified`, `skipped`, `failed`, `unknown`.
- `deliveries` speichert UIDVALIDITY/UID (IMAP) bzw. ETag (DAV) und den SHA-256 des gerenderten Objekts.
- Ein `integrity_check` läuft vor jedem Import.

Ein Element gilt nach erfolgreichem APPEND/PUT als `done`. `verified` wird nur gesetzt, wenn der Verify-Hook tatsächlich eine positive Rückmeldung liefert; die inhaltliche Rückprüfung ist noch nicht produktiv aktiviert.

---

## Fehlercodes

Die Codes sind stabil und werden nicht umnummeriert. Die vollständige Quelle ist `crates/p2m-core/src/error.rs`.

| Code | Bedeutung |
|------|-----------|
| `PST-101` | PST/OST gesperrt oder nicht lesbar |
| `PST-102` | Datei ist keine PST/OST |
| `PST-103` | beschädigte Struktur |
| `PST-104` | passwortgeschützt |
| `PST-105` | nicht unterstützte Kodierung |
| `PST-201` | Ordnerzyklus |
| `PST-202` | Element nicht lesbar (der Lauf wird fortgesetzt) |
| `PST-203` | ungültige MAPI-Eigenschaft |
| `MIME-301` | Header-Injection abgewehrt |
| `MIME-302` | RTF nicht entpackbar |
| `MIME-303` | Anhang zu groß |
| `MIME-304` | TNEF nicht dekodierbar |
| `CAL-401` | inkonsistente Wiederholung |
| `CAL-402` | Hijri/nicht unterstütztes Muster |
| `CAL-403` | Zeitzone unbekannt/UTC-Ersatz |
| `CAL-404` | Ausnahme ohne Original |
| `VCF-501` | Kontakt ohne FN |
| `VCF-502` | Kontaktfoto zu groß |
| `VCF-503` | VLIST nicht unterstützt |
| `IMAP-601` | Authentifizierung fehlgeschlagen |
| `IMAP-602` | Quota überschritten |
| `IMAP-603` | Ordnerfehler |
| `IMAP-604` | APPEND abgelehnt |
| `IMAP-605` | Verbindung verloren |
| `IMAP-606` | Verify-Abweichung |
| `DAV-701` | DAV-Authentifizierung |
| `DAV-702` | DAV-Discovery-Fehler |
| `DAV-703` | DAV-Zugriff verweigert |
| `DAV-704` | UID-Konflikt |
| `DAV-705` | ETag-Konflikt |
| `DAV-706` | Verify-Abweichung |
| `DAV-707` | Ressource zu groß |
| `ENG-801` | Journalfehler |
| `ENG-802` | Plan hat sich geändert |
| `ENG-803` | Lauf abgebrochen |
| `ENG-804` | unerwarteter Zustand |
| `IO-901` | Datenordner nicht beschreibbar |
| `IO-902` | Datenträger voll |
| `IO-903` | Temp-Datei fehlgeschlagen |
| `IO-904` | Log-Schreibfehler |
| `CFG-001` | Konfiguration ungültig |
| `TGT-001` | Ziel nicht konfiguriert oder ungültig |
| `SRC-001` | Quelle ungültig |

---

## Tests

```bash
cargo test --workspace --locked
cargo fmt --all -- --check
```

Aktuell enthalten:

- **Core:** Ordnerauswahl, Zielzuordnung, Plan-Hash, Journal-Zustände, Resume inkl. getrenntem Ziel-Fingerabdruck und Fortsetzung nach einem Elementfehler.
- **Formats:** MIME-Header/Body/Anhang, Quoted-Printable, RFC-2047-Kurzwörter, Anzeigenamen-Quoting, vCard 3.0, Verteilergrenze, iCalendar inkl. wöchentlicher RRULE.
- **Targets:** modifiziertes UTF-7.
- **PST-Leser:** fehlende Nachrichtenknoten werden als `PST-202` statt als struktureller Schaden gemeldet; sieben Termine ohne Sub-Node-Tree (`bidSub = 0`) werden gelesen; eine abgeschnittene PST erzeugt beim Scan eine Warnung.
- **GUI:** Kontrastmatrix aller Textfarb-Rollen, Kontrast der tatsächlich gezeichneten Text-Shapes, automatische SOGo-URL-Erzeugung inklusive echter TextEdit-Eingabe im headless Zielbildschirm, Änderungen an Basis/Benutzer, getrenntem manuellem Kalender-/Kontakt-Zustand und Basis-URLs mit `/SOGo` bzw. `/mail/`, headless PST → Ordner → Ziel → Plan mit echter PST-Fixture, klickbare Ordnerauswahl, sichtbare Navigation bei 120 Ordnern, feste Fußleisten bei kleinen Fenstern, ein sichtbarer Startfehler im Report statt eines hängenden Ablaufs, Erhalt von Scan-Hinweisen und eine korrekte Zielzeile ohne doppelten Host bei E-Mail-Benutzern.
- **End-to-End:** echte Engine, echter IMAP-Client und echter DAV-Client gegen lokale Mock-Server; eine Mail wird per `APPEND` geschrieben, Termin und Kontakt werden per `PUT` als iCalendar/vCard übertragen; sieben Termine ohne Sub-Node-Tree werden als Kalendertermine geschrieben.

Aktuell: **15 Tests im Core, 10 in den Formaten, 1 in den Targets, 4 im PST-Leser, 23 in der GUI und 2 End-to-End-Tests = 55 gesamt.**

Die CI führt keine Live-IMAP-/DAV-Tests gegen einen echten Server aus. Der End-to-End-Test verwendet stattdessen lokale Mock-Server und benötigt kein mailcow/SOGo.

### PST-Fixtures

Für die automatisierten Tests liegen drei geprüfte Binär-Fixtures im Repository:

- `crates/p2m-app/tests/fixtures/migration-sample.pst` aus dem `pypstreader`-Fixture-Korpus (`javalibpst-dist-list.pst`, MIT/Apache-2.0), SHA-256 `c86841da106036b5abe5a2141dc7644cbb2bf8b504873515eb35a2efeb8c28ac`.
- `crates/p2m-app/tests/fixtures/mail-sample.pst` aus demselben Korpus (`pstsdk-sample2.pst`, MIT/Apache-2.0), SHA-256 `587a1ae2785eb218d7d42a98d43ded546aa72670908269d7b3ab25a711a91871`.
- `crates/p2m-app/tests/fixtures/appointments-no-subnode.pst`, synthetisch mit pstsmith 0.1.0 erzeugt und anschließend bei sieben Terminen auf `bidSub = 0` gesetzt; SHA-256 `7d087d11d9daaae1c98410beccdb0d1a76148afb149b6cc26ccc8f46788609e6`.

Details und Erzeugung stehen in [`crates/p2m-app/tests/fixtures/README.md`](crates/p2m-app/tests/fixtures/README.md). Weitere PSTs sind nicht im Repository, weil Herkunft und Lizenz je Datei geprüft werden müssen.

---

## Fehlerbehebung

### „Keine PST/OST-Datei“

- Datei ist eine Outlook-`.msg` (kein PST) oder ein beschädigtes Archiv.
- Datei ist passwortgeschützt (`PST-104`).
- Datei wird von Outlook exklusiv gesperrt: Outlook schließen und erneut versuchen (`PST-101`).

### `PST-103` / `PST-202`

- `PST-103` bedeutet, dass die PST-Struktur nicht lesbar ist. Schließen Sie Outlook, prüfen Sie die Datei mit `scanpst.exe` (im Outlook-Installationsordner) und lesen Sie sie danach erneut ein.
- `PST-202` betrifft ein einzelnes Element. Der Lauf schreibt die übrigen Elemente weiter und bleibt offen; beim nächsten Start werden nur die fehlerhaften Elemente erneut versucht. Die Ergebnisanzeige nennt Ordner und Betreff.
- `Missing Sub-Node Tree on message` bei einem Termin ohne Teilnehmer/Anhänge ist kein Datenschaden: Outlook schreibt solche Elemente ohne Sub-Node-Tree, der Leser öffnet sie ab diesem Stand mit leerer Empfänger-/Anhangsliste.
- Eine abgeschnittene oder beschädigte PST wird beim Scan mit einem Warnhinweis gemeldet, statt Elemente stillschweigend zu übergehen.

### IMAP `IMAP-601`

- App-Passwort statt Hauptpasswort verwenden.
- Benutzer ist die vollständige E-Mail-Adresse.
- Port 993 und TLS aktiviert.
- Serverzertifikat prüfen; keine Option zum Deaktivieren der Prüfung.

### DAV `DAV-701` / `DAV-703`

- App-Passwort muss DAV-Zugriff haben.
- SOGo-Basis mit oder ohne `/SOGo` eintragen (`https://mail.example.de` oder `https://mail.example.de/SOGo`); die App erzeugt `/SOGo/dav/<email>/Calendar/personal/` bzw. `/Contacts/personal/` daraus.
- Bei einem Reverse-Proxy-Prefix (z. B. `https://mail.example.de/mail`) bleibt dieser Prefix erhalten.
- Eigene Collection-URLs werden nur verwendet, wenn sie manuell eingetragen wurden; „SOGo-URLs neu erzeugen“ stellt die automatische Ableitung wieder her.
- Kein URL-Encoding des `@` in der SOGo-Benutzerkomponente nötig; die App kodiert nur den Ressourcennamen.

### „Ordner konnte nicht angelegt werden“

- Der Zielaccount darf keine Ordner anlegen (Mailbox-Quota oder Rechte).
- Ordnername enthält ein für den Server ungültiges Zeichen.
- Bei Dovecot ist `.` der Trenner; die App bildet `/` bereits auf `.` ab.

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

```text
crates/
  p2m-core/      Domänenmodell, Fehlercodes, Konfiguration, Journal, Engine, Plan, SOGo-URLs
  p2m-pst/       PST-Leser (vendored outlook-pst), MAPI-Extraktion, Anhänge
  p2m-formats/   MIME, iCalendar (MS-OXOCAL), vCard 3.0
  p2m-targets/   IMAP (io-imap), CalDAV/CardDAV (ureq)
  p2m-cli/       Headless-CLI `p2m`
  p2m-app/       egui/eframe-Wizard `pst2mailcow`
vendor/
  outlook-pst/   gepatchter Parser 1.2.0 (siehe PATCH.md)
```

### Engine

Die Engine ist netzwerk- und formatfrei. Sie kennt nur Trait-Objekte:

- `ItemSource` liest ein `MapiItem` aus der Quelle.
- `Renderer` erzeugt `Rendered` (Bytes, Content-Type, Fidelity, Warnungen, Ressourcenname).
- `MailSink` und `DavSink` schreiben in die Ziele.
- `Journal` protokolliert Zustände und Deliveries.

Dadurch sind CLI und GUI identisch, und die Engine ist ohne Server testbar. Ein Fehler beim Lesen eines einzelnen Elements wird als `PST-202` journalisiert; nur strukturelle oder Ziel-Fehler stoppen den Lauf.

### PST-Zugriff und vendored Parser

`outlook-pst` stellt einen objekt-sicheren `Store` bereit, aber die Anhangsdaten sind nur über die konkreten Typen `UnicodeMessage`/`AnsiMessage` erreichbar. Der Leser hält deshalb den konkreten Store und öffnet Nachrichten über die konkreten Reader. Die Anhang-Row-ID der Anhangstabelle ist die NID des Anhangsobjekts (Typ `0x05`), nicht `PR_ATTACH_NUM`.

Version 1.2.0 liegt unter `vendor/outlook-pst` und enthält genau einen lokalen Patch: Nachrichten mit `bidSub = 0` (z. B. Termine ohne Teilnehmer oder Anhänge) werden mit leerer Empfänger-/Anhangsliste geöffnet. Die Begründung und der Patch-Stand stehen in [`vendor/outlook-pst/PATCH.md`](vendor/outlook-pst/PATCH.md); die Lizenz unter [`vendor/outlook-pst/LICENSE-MIT`](vendor/outlook-pst/LICENSE-MIT).

### SOGo-URLs

`p2m-core::sogo` normalisiert die Basis-URL, entfernt ein vorhandenes `/SOGo`-Segment und hängt den kanonischen Pfad `/SOGo/dav/<user>/Calendar/personal/` bzw. `/Contacts/personal/` an. Reverse-Proxy-Prefixe bleiben erhalten; fehlendes Schema wird HTTPS. Die GUI und `RunConfig::load` verwenden dieselbe Funktion. Explizit gesetzte Collection-URLs werden nie überschrieben.

### MIME

Eigener Renderer statt `mail-parser`, damit Header-Injection, Bcc-Leaks und nicht-deterministische Message-IDs kontrollierbar sind. Bcc wird nie in den gespeicherten Header geschrieben.

### DAV

Basic Auth, deterministische Ressourcennamen. Vor dem PUT wird per GET geprüft, ob die Ressource bereits existiert; wenn ja, wird sie nicht überschrieben. Das macht den Import idempotent, ohne auf SOGo-spezifische `If-None-Match`-Semantik zu vertrauen.

---

## Releases und CI

- **CI** (`.github/workflows/ci.yml`) läuft bei Pushes auf `main` und bei Pull Requests: Formatierung, Workspace-Tests, Linux-Build und der portable Windows-MSVC-Build mit statischer CRT.
- **Release** (`.github/workflows/release.yml`) läuft bei einem `v*`-Tag: baut GUI und CLI, prüft `p2m.exe --help`, packt die EXEs mit README, Beispielkonfiguration, Changelog und Lizenzen in ein ZIP und veröffentlicht ZIP, Einzel-EXE und `SHA256SUMS.txt`.
- Das Release-ZIP enthält zusätzlich `LICENSE-outlook-pst-MIT` und `OUTLOOK-PST-PATCH.md` für den vendored Parser.
- Ein neues Release wird erst nach der Live-Abnahme gegen einen echten mailcow-/SOGo-Server erstellt. Die lokalen Mock-Tests ersetzen diese Abnahme nicht.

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
| `url` | SOGo-Pfad-Ableitung | MIT OR Apache-2.0 |

Die vollständige transitive Liste und die Hinweise zum vendored Parser stehen in [`THIRD_PARTY.md`](THIRD_PARTY.md). Die Liste lässt sich mit `cargo license` erzeugen.

---

## Danksagung

- Microsoft für die öffentliche PST-/MAPI-Spezifikation.
- Den Maintainern von `outlook-pst`, `io-imap`, `egui`/`eframe` und `ureq`.
- Den öffentlichen PST-Fixture-Sammlungen, die eine Prüfung ohne echte Postfächer ermöglichen.
