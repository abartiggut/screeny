# Screeny

Windows-App für Screenshots, Markierungen und bebilderte Anleitungen von [abartiggut GmbH](https://abartiggut.ch/).

- Bereiche, Fenster und ganzen Monitor aufnehmen.
- Vertikal scrollende Inhalte aus überlappenden Aufnahmen zusammensetzen.
- Bilder mit Pfeilen, Formen, Text, transparenten Sprechblasen und Nummern markieren. Zuschneiden, drehen, per Rechtsklick **Bild kopieren** oder als PNG/JPEG exportieren.
- Screeny kann optional im Windows-Infobereich starten und Aufnahmen über die Druck-Taste auslösen. Ist die Taste dem Snipping Tool zugewiesen, ändert Screeny die Windows-Belegung nur mit deiner Zustimmung.

![Screeny-Vorschau mit fiktiven Daten](docs/screeny-vorschau.png)

## Lokal bauen

Mit dem im Repository angegebenen Rust-Toolchain und dem passenden Windows-Linker:

```powershell
cd app
cargo build --locked
cargo test --locked
```

Für ein portables x64-Paket im Projektordner `pwsh -File .\scripts\package-windows.ps1` ausführen. Das Skript legt ZIP und Prüfsumme in `app/target/dist` ab. Die EXE ist nicht digital signiert.

Screeny setzt Scrollaufnahmen nach Bildüberlappung zusammen. Wähle den scrollenden Inhalt möglichst eng, scrolle nur in eine Richtung und lass die Bilder ausreichend überlappen. Bei mehrdeutiger Überlappung bricht Screeny ab. Weichzeichnung eignet sich nicht zum Schwärzen vertraulicher Inhalte.

Automatisch gespeicherte Aufnahmen überschreiben keine vorhandenen Dateien. Ist ein Dateiname schon belegt, vergibt Screeny eine laufende Nummer.

## Lokaler MCP

Optional kann Screeny einen lokalen MCP-Client beim Schreiben von Dokumentationen unterstützen. Mit dem vollständigen Pfad der EXE und den Argumenten `--mcp --workspace <Doku-Ordner>` starten. Der Client muss in einer interaktiven Windows-Sitzung laufen. Der Prozess spricht über Standard-Ein- und Ausgabe, nicht über einen Netzwerkport.

Vor einer Live-Aufnahme blendet Screeny einen sichtbaren Hinweis ein; es gibt keinen separaten Bestätigungsklick. Die Aufnahmen liegen im gewählten Ordner, Vorschauen gehen auf Anfrage an den MCP-Client. Verwende nur freigegebene Bildschirmbereiche und beachte, wie dein Client die Bilddaten weiterverarbeitet.

## Quellcode

Screenys eigener Quellcode steht unter [GPL-3.0-only](LICENSE). Der Herkunftshinweis zu abartiggut GmbH steht in [NOTICE.md](NOTICE.md). Abhängigkeiten und eingebettete Schriften behalten ihre eigenen Lizenzen. Verbesserungen sind als Pull Request willkommen: siehe [CONTRIBUTING.md](CONTRIBUTING.md). Bildschirmaufnahmen und Doku-Dateien gehören nicht ins Repository.
