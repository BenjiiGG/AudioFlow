//! Keeps the source and the catalogs in `i18n/` in step.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

struct Text {
    /// As the compiler sees it, without escapes.
    value: String,
    /// `tr`, `trf` or nothing.
    call: &'static str,
    at: String,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if p.is_dir() {
            sources(&p, out);
        } else if name.ends_with(".rs") && !["tests.rs", "tour.rs"].contains(&&*name) {
            out.push(p);
        }
    }
}

/// String literals of the program itself: neither comments nor unit tests.
fn texts(path: &Path) -> Vec<Text> {
    let src = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let end = [
        "\n#[cfg(test)]\nmod tests {",
        "\n#[cfg(test)]\npub(crate) mod tests {",
    ]
    .iter()
    .filter_map(|m| src.find(m))
    .min()
    .unwrap_or(src.len());
    let c: Vec<char> = src[..end].chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 1);
    while i < c.len() {
        match c[i] {
            '\n' => line += 1,
            '/' if c.get(i + 1) == Some(&'/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            // A character, not a lifetime.
            '\'' if c.get(i + 2) == Some(&'\'') => i += 2,
            '\'' if c.get(i + 1) == Some(&'\\') => {
                i += 3;
                while c[i] != '\'' {
                    i += 1;
                }
            }
            '"' => {
                let before: String = c[i.saturating_sub(80)..i].iter().collect();
                let before = before.trim_end();
                let call = if before.ends_with("trf!(") {
                    "trf"
                } else if before.ends_with("tr!(") {
                    "tr"
                } else {
                    ""
                };
                let at = format!("{}:{line}", path.display());
                let mut value = String::new();
                i += 1;
                while c[i] != '"' {
                    if c[i] == '\n' {
                        line += 1;
                    }
                    if c[i] == '\\' {
                        i += 1;
                        match c[i] {
                            'n' => value.push('\n'),
                            't' => value.push('\t'),
                            'u' => {
                                let hex: String =
                                    c[i + 2..].iter().take_while(|x| **x != '}').collect();
                                i += hex.len() + 2;
                                let n = u32::from_str_radix(&hex, 16).unwrap();
                                value.push(char::from_u32(n).unwrap());
                            }
                            other => value.push(other),
                        }
                    } else {
                        value.push(c[i]);
                    }
                    i += 1;
                }
                out.push(Text { value, call, at });
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn all() -> Vec<Text> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(root().join("crates")).unwrap() {
        let p = e.unwrap().path();
        if !p.file_name().unwrap().to_string_lossy().contains("i18n") {
            sources(&p.join("src"), &mut files);
        }
    }
    assert!(files.len() > 40, "{}", files.len());
    files.iter().flat_map(|f| texts(f)).collect()
}

fn catalogs() -> Vec<(String, BTreeMap<String, String>)> {
    std::fs::read_dir(root().join("i18n"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&p).unwrap();
            (name, serde_json::from_str(&text).unwrap())
        })
        .collect()
}

fn holes(t: &str) -> BTreeSet<String> {
    t.split('{')
        .skip(1)
        .filter_map(|h| h.split_once('}'))
        .map(|(h, _)| h.to_owned())
        .collect()
}

#[test]
fn every_text_is_translated_and_no_translation_is_left_over() {
    let texts = all();
    let known: BTreeSet<&str> = texts.iter().map(|t| t.value.as_str()).collect();
    for (name, cat) in catalogs() {
        let missing: Vec<_> = texts
            .iter()
            .filter(|t| !t.call.is_empty() && !cat.contains_key(&t.value))
            .map(|t| format!("{}: {}", t.at, t.value))
            .collect();
        assert!(missing.is_empty(), "missing in {name}: {missing:#?}");
        let unused: Vec<_> = cat.keys().filter(|k| !known.contains(k.as_str())).collect();
        assert!(unused.is_empty(), "no longer used, in {name}: {unused:#?}");
        for (es, other) in &cat {
            assert_eq!(holes(es), holes(other), "values of {es:?} in {name}");
            assert_eq!(
                es.starts_with(' ') || es.ends_with(' '),
                other.starts_with(' ') || other.ends_with(' '),
                "spaces around {es:?} in {name}"
            );
        }
    }
}

/// Catches a text shown without `tr!`: those with Spanish letters and those
/// translated somewhere else. The rest look like identifiers.
#[test]
fn spanish_texts_go_through_tr() {
    let known: BTreeSet<String> = catalogs().remove(0).1.into_keys().collect();
    // Tables whose texts go through `lookup` when they are shown.
    let tables = [
        "templates.rs",
        "online.rs",
        "app.rs",
        "cables.rs",
        "folders.rs",
    ];
    // A language's own name, and something only the program sees.
    let allowed = ["Español", "Aplicación simulada"];
    let loose: Vec<_> = all()
        .into_iter()
        .filter(|t| t.call.is_empty() && !allowed.contains(&t.value.as_str()))
        .filter(|t| {
            let table = tables.iter().any(|f| t.at.contains(f));
            match known.contains(&t.value) {
                true => !table,
                false => t.value.contains(|c| "áéíóúñÁÉÍÓÚÑ¿¡«".contains(c)),
            }
        })
        .map(|t| format!("{}: {}", t.at, t.value))
        .collect();
    assert!(loose.is_empty(), "{loose:#?}");
}
