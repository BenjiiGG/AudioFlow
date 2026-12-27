# Notes for coding agents

## Environment

- Windows, Rust 1.85 or later (`msrv` is enforced by clippy), MSVC.
- `windows` 0.101, `egui`/`eframe` 0.38, `rtrb` 0.4. Check the signatures in the source
  of the installed version before using them; egui changes a lot between versions.
- Files are UTF-8 with accents and emoji. Windows PowerShell 5.1 damages them with
  `Get-Content`/`Set-Content`: use another way to edit.

## Commands

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p audioflow-app -- --simulated
```

## Rules that must not be broken

- [Rules of the audio thread](ARCHITECTURE.md#rules-of-the-audio-thread).
- Nothing is recorded, sent to a virtual microphone or monitored from a microphone
  unless the user turns it on.
- No telemetry. Internet only after an action of the user, and listed in
  [PRIVACY.md](PRIVACY.md).
- Never test with real recordings, devices or cables in use: `--simulated` and
  `--data-dir` exist for that.
- Every visible text goes through `tr!`/`trf!`, with its English in `i18n/en.json`.
- Deleting or replacing something of the user asks first.
- `unsafe` only in `audioflow-windows`, with a `SAFETY` comment.

## Traps

- With the window hidden, eframe does not call `App::ui`. What must work in the tray
  goes in `App::logic`. eframe ignores `ViewportCommand::Visible(true)` while hidden:
  use `audioflow_windows::window::show_and_focus`.
- `PROPVARIANT` frees what it points to when dropped. Wrap it in `ManuallyDrop` if it
  points to borrowed data.
- `Ui::columns` justifies the text: put the content in `ui.vertical`.
- MyInstants has no public interface: `online::parse` reads its pages. If it stops
  giving results: `cargo test -p audioflow-soundboard --lib -- --ignored`.
