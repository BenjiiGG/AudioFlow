//! AudioFlow entry point.
//!
//! Flags:
//!   --simulated   use the hardware-free simulated backend (flagged in the UI)
//!   --minimized   start minimized
//!   --data-dir <folder>   keep everything in that folder
//!   --quit        close the AudioFlow that is running and exit; the exit code
//!                 is 1 if it is still running after 15 seconds
//!
//! With a file called `portable.txt` next to the program, everything is kept in
//! a `data` folder there.

// Release builds are GUI apps without a console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use audioflow_i18n::trf;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Folder for all the data, if it is not the usual one.
fn data_dir(args: &[String], exe: Option<&Path>) -> Option<PathBuf> {
    let given = args.iter().position(|a| a == "--data-dir");
    if let Some(d) = given.and_then(|i| args.get(i + 1)) {
        return Some(std::path::absolute(d).unwrap_or_else(|_| d.into()));
    }
    let here = exe?.parent()?;
    here.join("portable.txt")
        .is_file()
        .then(|| here.join("data"))
}

fn init_logging(data: Option<&Path>) {
    let filter = tracing_subscriber::EnvFilter::try_from_env("AUDIOFLOW_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let dir = match data {
        Some(d) => Some(d.join("logs")),
        None => directories::ProjectDirs::from("", "AudioFlow", "AudioFlow")
            .map(|d| d.data_local_dir().join("logs")),
    };
    let file = dir.and_then(|dir| {
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("audioflow.log");
        // Append (a second launch that only forwards to the running instance must
        // not wipe its log); keep one old file when it grows past 2 MB.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 2 * 1024 * 1024) {
            let _ = std::fs::rename(&path, dir.join("audioflow.old.log"));
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
    });
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false);
    match file {
        Some(f) => builder.with_writer(Mutex::new(f)).init(),
        None => builder.init(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let simulated = args.iter().any(|a| a == "--simulated");
    #[cfg(windows)]
    if args.iter().any(|a| a == "--quit") {
        std::process::exit(i32::from(!audioflow_ui::quit_running(simulated, 15)));
    }
    let data_dir = data_dir(&args, std::env::current_exe().ok().as_deref());
    init_logging(data_dir.as_deref());
    let opts = audioflow_ui::LaunchOptions {
        simulated,
        start_minimized: args.iter().any(|a| a == "--minimized"),
        data_dir,
    };
    tracing::info!(
        "{}",
        trf!(
            "AudioFlow {} iniciando (simulado: {})",
            env!("CARGO_PKG_VERSION"),
            opts.simulated
        )
    );
    if let Err(e) = audioflow_ui::run(opts) {
        tracing::error!("{}", trf!("error fatal: {e}"));
        eprintln!("AudioFlow: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_goes_to_the_chosen_folder_or_next_to_a_portable_copy() {
        let here = std::env::temp_dir().join(format!("af-portable-{}", std::process::id()));
        std::fs::create_dir_all(&here).expect("dir");
        let exe = here.join("audioflow.exe");
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(data_dir(&args(&["x"]), Some(&exe)), None);
        assert_eq!(data_dir(&args(&["x", "--data-dir"]), Some(&exe)), None);
        let given = here.join("otra");
        let text = given.display().to_string();
        assert_eq!(
            data_dir(&args(&["x", "--data-dir", &text]), Some(&exe)),
            Some(given)
        );
        std::fs::write(here.join("portable.txt"), "").expect("marker");
        assert_eq!(data_dir(&args(&["x"]), Some(&exe)), Some(here.join("data")));
        let _ = std::fs::remove_dir_all(&here);
    }
}
