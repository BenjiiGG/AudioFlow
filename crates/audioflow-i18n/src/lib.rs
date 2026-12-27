//! Language of the texts AudioFlow shows.
//!
//! The source has them in Spanish: `tr!("Mezclador")`, `trf!("{n} canales")`.
//! `i18n/en.json` maps each one to English; whatever is missing there stays in
//! Spanish. To add a language: a new JSON file, one entry in `CATALOGS` of
//! `audioflow-i18n-macros` and one [`Lang`].
//!
//! Never used on the audio threads: `trf!` allocates.

use std::sync::atomic::{AtomicU8, Ordering};

pub use audioflow_i18n_macros::{tr, trf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Lang {
    #[default]
    Spanish = 0,
    English = 1,
}

impl Lang {
    /// For a Windows / BCP 47 name such as `es-ES`. English for the rest of
    /// the world.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.split(['-', '_']).next().unwrap_or("");
        // Mostly understood by readers of the other languages of Spain too.
        if ["es", "ca", "gl", "eu"].contains(&primary.to_ascii_lowercase().as_str()) {
            Lang::Spanish
        } else {
            Lang::English
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set(l: Lang) {
    LANG.store(l as u8, Ordering::Relaxed);
}

/// Position of the current language in the macros' lists.
pub fn index() -> u8 {
    LANG.load(Ordering::Relaxed)
}

/// Translates a text held in a table. The same text if it has no translation.
pub fn lookup(text: &'static str) -> &'static str {
    const EN: &[(&str, &str)] = audioflow_i18n_macros::catalog!(0);
    if index() != Lang::English as u8 {
        return text;
    }
    match EN.binary_search_by(|(es, _)| (*es).cmp(text)) {
        Ok(i) => EN[i].1,
        Err(_) => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_language_decides() {
        for (tag, want) in [
            ("es-ES", Lang::Spanish),
            ("es_MX", Lang::Spanish),
            ("ca-ES", Lang::Spanish),
            ("en-US", Lang::English),
            ("de-DE", Lang::English),
            ("", Lang::English),
        ] {
            assert_eq!(Lang::from_tag(tag), want, "{tag}");
        }
    }
}
