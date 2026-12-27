//! Known folders and free disk space.

use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Music, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

/// The user's Music folder, wherever they moved it (OneDrive, another drive…).
pub fn music() -> Option<PathBuf> {
    // SAFETY: the returned string is copied before being freed, as documented.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Music, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Bytes the user can still write on the drive that holds `path` (which must
/// exist).
pub fn free_bytes(path: &Path) -> Option<u64> {
    let p = HSTRING::from(path.as_os_str());
    let mut free = 0u64;
    // SAFETY: `p` outlives the call and `free` is a valid out pointer.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(p.as_ptr()), Some(&mut free), None, None).ok()? };
    Some(free)
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_folder_and_free_space() {
        assert!(super::music().is_some_and(|p| p.is_absolute()));
        assert!(super::free_bytes(&std::env::temp_dir()).is_some_and(|b| b > 0));
        assert_eq!(
            super::free_bytes(std::path::Path::new("Q:\\no existe")),
            None
        );
    }
}
