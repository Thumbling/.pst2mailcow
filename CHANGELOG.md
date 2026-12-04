# Changelog

Alle wesentlichen Änderungen an `pst2mailcow`. Das Format orientiert sich an
[Keep a Changelog](https://keepachangelog.com/de/1.1.0/); die Versionen folgen
[Semantic Versioning](https://semver.org/lang/de/).

## [Unreleased]

### Behoben

- **PST-202:** Ein fehlender Nachrichtenknoten wird als Elementfehler gemeldet,
  statt den gesamten Lauf als strukturellen PST-Schaden abzubrechen. Bereits
  gelesene Elemente werden weiter migriert; fehlerhafte Elemente bleiben für
  einen erneuten Versuch im Journal.
- Nachrichten mit `bidSub = 0` (insbesondere Termine ohne Teilnehmer oder
  Anhänge) werden über den lokalen `outlook-pst`-Patch mit leerer Empfänger-
  und Anhangsliste geöffnet.
- Eine gesperrte oder nicht lesbare Quelldatei wird als `PST-101` gemeldet;
  eine fehlende Datei wird nicht mehr fälschlich als `PST-102` ausgegeben.
- Scan-Hinweise zu nicht lesbaren Elementen und zu einer zu geringen
  Elementanzahl bleiben in der GUI erhalten und werden in der CLI ausgegeben.

### Hinzugefügt

- Automatische Ableitung der persönlichen SOGo-CalDAV-/CardDAV-URLs aus
  `base_url` und `user` in GUI und CLI.
- GUI: Kalender- und Kontakt-URLs folgen Änderungen an SOGo-Basis oder
  Benutzer, solange sie nicht manuell überschrieben wurden. Der Button
  „SOGo-URLs neu erzeugen“ stellt die automatische Ableitung wieder her.
- Unterstützung für SOGo-Basis-URLs mit oder ohne `/SOGo`, mit
  `/SOGo/dav`-Pfad und mit Reverse-Proxy-Prefix (z. B. `/mail`).
- Eine sieben Termine umfassende PST-Fixture ohne Sub-Node-Tree sowie
  Reader- und End-to-End-Tests für diesen Fall.
- `CHANGELOG.md`; ab dem nächsten Release wird er auch ins Release-ZIP aufgenommen.

### Dokumentation

- README, Konfigurationsbeispiel, Fixture-Dokumentation und
  Drittanbieterhinweise auf den aktuellen Stand gebracht.
- PST-Fixtures und Testumfang dokumentiert (55 Tests).

## [0.1.0] - 2026-12-02

### Hinzugefügt

- Portable Windows-GUI (`pst2mailcow.exe`) und CLI (`p2m.exe`).
- PST-/OST-Lesestrecke für E-Mails, Termine und Kontakte.
- IMAP-Migration mit Ordnerstruktur, Flags und internem Datum.
- CalDAV-/CardDAV-Migration nach SOGo.
- SQLite-Journal mit Wiederaufnahme, Elementzuständen und Deliveries.
- Trockenlauf, Plan-Hash, `scan --render` und `verify`.
- Release-Workflow mit ZIP, Einzel-EXE und `SHA256SUMS.txt`.

[Unreleased]: https://github.com/Thumbling/.pst2mailcow/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/Thumbling/.pst2mailcow/releases/tag/v0.1.0
