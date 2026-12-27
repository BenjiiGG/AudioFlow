//! Names of the folders AudioFlow makes for the user, in the user's language.

use std::path::{Path, PathBuf};

/// Every name of each folder, in the order of `audioflow_i18n::Lang`.
pub type Names = [&'static str; 2];

pub const SOUNDS: Names = ["sonidos", "sounds"];
/// Inside [`SOUNDS`].
pub const CLIPS: Names = ["Grabaciones", "Recordings"];
/// Inside [`SOUNDS`].
pub const MY_VOICE: Names = ["Mi voz", "My voice"];
/// Inside [`SOUNDS`].
pub const SPEECH: Names = ["Texto a voz", "Text to speech"];
/// Inside [`SOUNDS`].
pub const ONLINE: Names = ["MyInstants", "MyInstants"];
/// Sessions, inside Music.
pub const SESSIONS: Names = ["AudioFlow Grabaciones", "AudioFlow Recordings"];
/// Sessions, when everything is kept together.
pub const PORTABLE_SESSIONS: Names = ["grabaciones", "recordings"];

/// The folder with the name it already has, so that changing the language does
/// not leave its content behind; a new one gets it from the current language.
pub fn named(parent: &Path, names: Names) -> PathBuf {
    let made = names.iter().map(|n| parent.join(n)).find(|p| p.is_dir());
    made.unwrap_or_else(|| {
        let i = usize::from(audioflow_i18n::index());
        parent.join(names.get(i).unwrap_or(&names[1]))
    })
}

/// Whether the file is directly in the folder of [`SOUNDS`] with these names.
pub fn stored_in(file: &Path, names: Names) -> bool {
    let mut up = file.ancestors().skip(1).filter_map(|p| p.file_name());
    let mut is = |names: Names| up.next().is_some_and(|n| names.iter().any(|x| n == *x));
    is(names) && is(SOUNDS)
}

/// Where a file of the folder [`SOUNDS`] is now, if everything was moved
/// together: a portable copy in another drive, a new computer… `None` if the
/// file is still where it says or cannot be found in the current folder.
pub fn moved(file: &Path, sounds: &Path) -> Option<PathBuf> {
    if file.starts_with(sounds) {
        return None;
    }
    let parts: Vec<_> = file.components().map(|c| c.as_os_str()).collect();
    let at = parts.iter().rposition(|c| SOUNDS.iter().any(|n| c == n))?;
    let now = parts[at + 1..]
        .iter()
        .fold(sounds.to_path_buf(), |p, c| p.join(c));
    (now.is_file() && !file.is_file()).then_some(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_keeps_the_name_it_was_made_with() {
        let dir = std::env::temp_dir().join(format!("af-folders-{}", std::process::id()));
        assert_eq!(named(&dir, SOUNDS), dir.join("sonidos"));
        std::fs::create_dir_all(dir.join("sounds")).expect("dir");
        assert_eq!(named(&dir, SOUNDS), dir.join("sounds"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sounds_are_found_after_moving_the_whole_folder() {
        let dir = std::env::temp_dir().join(format!("af-moved-{}", std::process::id()));
        let sounds = dir.join("sounds");
        std::fs::create_dir_all(sounds.join("My voice")).expect("dir");
        let file = sounds.join("My voice").join("a.wav");
        std::fs::write(&file, b"x").expect("wav");
        let old = Path::new("Q:/usb/data/sonidos/My voice/a.wav");
        assert_eq!(moved(old, &sounds), Some(file.clone()));
        // Still there, never there, or a file of the user kept somewhere else.
        assert_eq!(moved(&file, &sounds), None);
        assert_eq!(moved(&file, Path::new("Q:/other/sounds")), None);
        assert_eq!(moved(Path::new("Q:/usb/data/sounds/b.wav"), &sounds), None);
        assert_eq!(moved(Path::new("Q:/music/My voice/a.wav"), &sounds), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_are_recognised_in_any_language() {
        for p in ["x/sonidos/Mi voz/a.wav", "x/sounds/My voice/a.wav"] {
            assert!(stored_in(Path::new(p), MY_VOICE), "{p}");
            assert!(!stored_in(Path::new(p), CLIPS), "{p}");
        }
        assert!(!stored_in(Path::new("x/My voice/a.wav"), MY_VOICE));
    }
}
