# Drittanbieter und Lizenzen

Dieses Projekt steht unter MIT OR Apache-2.0. Die folgenden direkten
Abhängigkeiten werden zur Laufzeit eingebunden. Die vollständige transitive
Liste lässt sich mit `cargo license` erzeugen.

| Crate | Version | Zweck | Lizenz |
|-------|---------|-------|--------|
| base64 | 0.22 | MIME/DAV-Kodierung | MIT OR Apache-2.0 |
| chrono | 0.4 | IMAP-INTERNALDATE | MIT OR Apache-2.0 |
| compressed-rtf | 1.0 | MS-OXRTFCP | MIT OR Apache-2.0 |
| eframe | 0.37 | GUI-Fenster | MIT OR Apache-2.0 |
| egui | 0.37 | GUI | MIT OR Apache-2.0 |
| egui_extras | 0.37 | GUI-Hilfen | MIT OR Apache-2.0 |
| hex | 0.4 | Hex-Kodierung | MIT OR Apache-2.0 |
| io-imap | 0.12 | IMAP-Client | MIT OR Apache-2.0 |
| jiff | 0.2 | Datum/Zeit | Unlicense OR MIT |
| outlook-pst | 1.2.0 (vendored, gepatcht) | PST/OST-Parser | MIT |
| rfd | 0.15 | Dateidialog | MIT |
| rusqlite | 0.37 | SQLite-Journal | MIT |
| serde | 1.0 | Serialisierung | MIT OR Apache-2.0 |
| serde_json | 1.0 | Konfiguration | MIT OR Apache-2.0 |
| sha2 | 0.10 | SHA-256 | MIT OR Apache-2.0 |
| thiserror | 2.0 | Fehlertypen | MIT OR Apache-2.0 |
| unicode-normalization | 0.1 | NFC für Header | MIT OR Apache-2.0 |
| ureq | 2.12 | HTTPS/DAV | MIT OR Apache-2.0 |
| url | 2.5 | URL-/SOGo-Pfad-Ableitung | MIT OR Apache-2.0 |
| urlencoding | 2.1 | DAV-Pfade | MIT OR Apache-2.0 |
| uuid | 1.18 | IDs (Reserve) | Apache-2.0 OR MIT |

## Hinweise

- `rusqlite` bündelt SQLite (`bundled`); SQLite selbst ist gemeinfrei.
- `eframe`/`egui` nutzen je nach Backend `glow` (OpenGL) oder `wgpu`.
  Es wird keine WebView und keine separate UI-Laufzeit benötigt.
- `outlook-pst` 1.2.0 liegt unter `vendor/outlook-pst` und enthält genau einen
  lokalen Patch: Nachrichten ohne Sub-Node-Tree (`bidSub = 0`, z. B. Termine
  ohne Teilnehmer/Anhänge) werden mit leerer Empfänger-/Anhangsliste geöffnet.
  Die PST-Dateiformat-Implementierung stammt von Microsoft (MIT). Im
  Repository liegt die Lizenz unter `vendor/outlook-pst/LICENSE-MIT` und die
  Begründung unter `vendor/outlook-pst/PATCH.md`; im Release-ZIP heißen dieselben
  Dateien `LICENSE-outlook-pst-MIT` und `OUTLOOK-PST-PATCH.md`.
- Für die Fenster-/TLS-Stacks gelten zusätzlich die Lizenzen der
  transitiven Abhängigkeiten (z. B. `rustls`, `windows`, `winit`).
