# Building

## What you need

- Windows 10 or 11, 64 bits.
- [Rust](https://rustup.rs/) 1.85 or later with the `x86_64-pc-windows-msvc` toolchain.
- Visual Studio Build Tools with the C++ tools and a Windows SDK.
- Only for the installer: [NSIS 3](https://nsis.sourceforge.io/).

## Build and run

```powershell
cargo run -p audioflow-app --release
```

Without touching any device, with invented ones:

```powershell
cargo run -p audioflow-app -- --simulated
```

| Option | Effect |
|---|---|
| `--simulated` | Invented devices and applications. The real settings are neither read nor saved |
| `--minimized` | Starts in the system tray |
| `--data-dir <folder>` | Keeps everything in that folder |
| `--quit` | Asks the AudioFlow that is running to save and close |

`AUDIOFLOW_LOG=debug` makes the log more detailed.

## Check

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The tests use simulated devices. A few that need the Internet or press real keys are
marked `ignored` and are run by hand.

Add `-j 4` to the commands if the computer becomes slow while compiling.

## Demo data and screenshots

```powershell
cargo run -p audioflow-ui --example demo_data -- target/demo en
$env:AUDIOFLOW_SHOTS = "target/shots"; $env:AUDIOFLOW_SHOT_LANG = "en"
cargo run -p audioflow-app -- --simulated --data-dir target/demo
```

The first command creates invented settings, sounds and recordings. The last one, only
in debug builds, visits every page, saves a picture of each and closes. The pictures of
the documentation are made this way: never with real recordings or devices.

## Test with real devices

These examples are never run by the tests:

```powershell
cargo run -p audioflow-windows --example probe
cargo run -p audioflow-windows --example app_probe
```

The first lists the devices; the second, the applications with sound. With `--cable
"<name>"`, `probe` sends a tone through a virtual cable and measures it at the other
end: use a cable that nothing else is using.

## Packages

```powershell
.\scripts\package.ps1
```

It builds the release, the portable ZIP, the installer and `SHA256SUMS.txt` in
`target\packages`, and tries the installer in a separate folder without touching an
AudioFlow you may have installed.

### Reproducibility

The script removes the paths of the computer and the date of the program, and the ZIP
has fixed order and dates. The same commit gives the same files with the same version
of Rust, of the Microsoft linker, of the Windows SDK and of NSIS. A different version
of any of them can change the bytes; the release notes say which ones were used.
