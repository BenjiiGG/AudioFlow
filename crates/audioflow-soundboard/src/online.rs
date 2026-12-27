//! Browsing and downloading sounds from myinstants.com.
//!
//! The site has no public API, so its regular search / listing pages are parsed.
//! Requests happen only when the user searches, changes page or picks a sound:
//! one listing page or one file at a time, never in bulk. Everything here blocks
//! and must run on a worker thread.
//!
//! What comes back is untrusted: downloads are restricted to the site's own
//! media folder over HTTPS, bounded in size, and must decode as audio.

use audioflow_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::decode;

const SITE: &str = "https://www.myinstants.com";
const MEDIA_PREFIX: &str = "/media/sounds/";
const USER_AGENT: &str = concat!("AudioFlow/", env!("CARGO_PKG_VERSION"));
const MAX_PAGE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SOUND_BYTES: u64 = 20 * 1024 * 1024;

/// Site categories: (path segment, Spanish label).
pub const CATEGORIES: &[(&str, &str)] = &[
    ("memes", "Memes"),
    ("sound effects", "Efectos de sonido"),
    ("reactions", "Reacciones"),
    ("viral", "Virales"),
    ("tiktok trends", "TikTok"),
    ("whatsapp audios", "Audios de WhatsApp"),
    ("pranks", "Bromas"),
    ("games", "Juegos"),
    ("anime & manga", "Anime y manga"),
    ("movies", "Películas"),
    ("television", "Televisión"),
    ("music", "Música"),
    ("sports", "Deportes"),
    ("politics", "Política"),
];

#[derive(Debug, thiserror::Error)]
pub enum OnlineError {
    #[error("{}", trf!("no se pudo conectar con MyInstants: {0}", .0))]
    Network(String),
    #[error("{}", trf!("MyInstants respondió con un error ({0})", .0))]
    Status(u16),
    #[error("{}", tr!("la página de MyInstants ha cambiado y no se pueden leer los sonidos"))]
    Layout,
    #[error("{}", tr!("dirección de sonido no válida"))]
    BadUrl,
    #[error("{}", trf!("no se pudo guardar el archivo: {0}", .0))]
    Io(#[from] std::io::Error),
    #[error("{}", trf!("el archivo descargado no es un audio válido: {0}", .0))]
    NotAudio(#[from] decode::SoundError),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Query {
    /// Most popular in Spain, or in the United States in English.
    #[default]
    Popular,
    Recent,
    Search(String),
    /// Path segment from [`CATEGORIES`].
    Category(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlineSound {
    pub name: String,
    /// Site-relative media path (`/media/sounds/….mp3`): the sound's identity.
    pub media: String,
    pub color: [u8; 3],
}

impl OnlineSound {
    /// File name used on disk: the last segment of the media path, sanitised.
    pub fn file_name(&self) -> String {
        file_name(&self.media)
    }
}

fn file_name(media: &str) -> String {
    let (stem, ext) = media
        .rsplit('/')
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .unwrap_or(("sonido", "mp3"));
    let clean = |s: &str, max: usize| -> String {
        s.chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .take(max)
            .collect()
    };
    // The prefix also keeps reserved Windows names (CON, NUL…) out.
    format!("mi_{}.{}", clean(stem, 80), clean(ext, 5).to_lowercase())
}

/// Percent-encodes everything outside the unreserved set and `keep`.
fn encode(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || keep.contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The site has a version per language, and a ranking per country.
fn listing_url(q: &Query, page: u32) -> String {
    let page = page.max(1);
    let (lang, country) = if audioflow_i18n::index() == 0 {
        ("es", "es")
    } else {
        ("en", "us")
    };
    match q {
        Query::Popular => format!("{SITE}/{lang}/index/{country}/?page={page}"),
        Query::Recent => format!("{SITE}/{lang}/recent/?page={page}"),
        Query::Search(s) => format!("{SITE}/{lang}/search/?name={}&page={page}", encode(s, b"")),
        Query::Category(c) => format!("{SITE}/{lang}/categories/{}/?page={page}", encode(c, b"")),
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .https_only(true)
        .user_agent(USER_AGENT)
        .build()
        .into()
}

fn net_error(e: ureq::Error) -> OnlineError {
    match e {
        ureq::Error::StatusCode(c) => OnlineError::Status(c),
        e => OnlineError::Network(e.to_string()),
    }
}

/// Fetches one listing page. An empty list means "no (more) results".
pub fn list(q: &Query, page: u32) -> Result<Vec<OnlineSound>, OnlineError> {
    let mut res = match agent().get(listing_url(q, page)).call() {
        Ok(r) => r,
        // The site answers 404 both for no matches and past the last page.
        Err(ureq::Error::StatusCode(404)) => return Ok(Vec::new()),
        Err(e) => return Err(net_error(e)),
    };
    let html = res
        .body_mut()
        .with_config()
        .limit(MAX_PAGE_BYTES)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(net_error)?;
    let sounds = parse(&html);
    if sounds.is_empty() && html.contains("class=\"instant\"") {
        return Err(OnlineError::Layout);
    }
    Ok(sounds)
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = s.find(start)? + start.len();
    let len = s[from..].find(end)?;
    Some(&s[from..from + len])
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let entity = rest.find(';').filter(|e| *e <= 10).and_then(|end| {
            let ch = match &rest[1..end] {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                e => e
                    .strip_prefix("#x")
                    .or_else(|| e.strip_prefix("#X"))
                    .map(|h| u32::from_str_radix(h, 16))
                    .or_else(|| e.strip_prefix('#').map(|d| d.parse()))
                    .and_then(Result::ok)
                    .and_then(char::from_u32),
            }?;
            Some((ch, end + 1))
        });
        match entity {
            Some((ch, used)) => {
                out.push(ch);
                rest = &rest[used..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_color(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([c(0)?, c(2)?, c(4)?])
}

/// Only audio files directly inside the site's media folder are accepted.
fn valid_media(m: &str) -> bool {
    m.strip_prefix(MEDIA_PREFIX)
        .is_some_and(|f| !f.is_empty() && !f.contains(['/', '\\', '?', '#']) && !f.contains(".."))
        && decode::is_supported(Path::new(m))
}

fn parse(html: &str) -> Vec<OnlineSound> {
    let mut out: Vec<OnlineSound> = Vec::new();
    for block in html.split("<div class=\"instant\">").skip(1) {
        let Some(media) = between(block, "play('", "'").map(unescape) else {
            continue;
        };
        let Some(name) = between(block, "class=\"instant-link", "</a>")
            .and_then(|a| a.split_once('>'))
            .map(|(_, n)| unescape(n).trim().to_string())
        else {
            continue;
        };
        if name.is_empty() || !valid_media(&media) || out.iter().any(|s| s.media == media) {
            continue;
        }
        let color = between(block, "background-color:", ";")
            .and_then(parse_color)
            .unwrap_or([120, 120, 130]);
        out.push(OnlineSound { name, media, color });
    }
    out
}

/// Downloads a sound into `dir` (reusing an existing copy) and checks that it
/// really decodes. Nothing is left behind if any step fails.
pub fn download(sound: &OnlineSound, dir: &Path) -> Result<PathBuf, OnlineError> {
    if !valid_media(&sound.media) {
        return Err(OnlineError::BadUrl);
    }
    let path = dir.join(sound.file_name());
    if path.exists() {
        return Ok(path);
    }
    let url = format!("{SITE}{}", encode(&sound.media, b"/%"));
    let bytes = agent()
        .get(url)
        .call()
        .map_err(net_error)?
        .body_mut()
        .with_config()
        .limit(MAX_SOUND_BYTES)
        .read_to_vec()
        .map_err(net_error)?;
    std::fs::create_dir_all(dir)?;
    // Keep the extension last so the decoder can use it as a format hint.
    let tmp = dir.join(format!(
        "descargando-{}-{}",
        std::process::id(),
        sound.file_name()
    ));
    let checked = std::fs::write(&tmp, &bytes)
        .map_err(OnlineError::from)
        .and_then(|_| {
            let mut probe = [0f32; 512];
            if decode::Decoder::open(&tmp)?.read(&mut probe) == 0 {
                return Err(decode::SoundError::NoAudio.into());
            }
            std::fs::rename(&tmp, &path)?;
            Ok(())
        });
    if checked.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    checked.map(|_| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r##"<div class="instant">
<div class="circle small-button-background" style="background-color:#0720FF;"></div>
<button class="small-button" onclick="play('/media/sounds/huss.mp3', 'loader-1', 'huss-1')" type="button"></button>
<a href="/es/instant/huss-1/" class="instant-link link-secondary">Rock &amp; Roll &#x27;n&#39; ya</a>
</div>
<div class="instant"><button onclick="play('/media/sounds/../../etc/x.mp3', 'l')"></button><a class="instant-link">Fuera</a></div>
<div class="instant"><button onclick="play('https://evil.example/x.mp3', 'l')"></button><a class="instant-link">Otro sitio</a></div>
<div class="instant"><button onclick="play('/media/sounds/virus.exe', 'l')"></button><a class="instant-link">No audio</a></div>
<div class="instant"><button onclick="play('/media/sounds/huss.mp3', 'l')"></button><a class="instant-link">Repetido</a></div>
<div class="instant"><button onclick="play('/media/sounds/sin-color.mp3', 'l')"></button><a class="instant-link">Señora</a></div>"##;

    #[test]
    fn parses_sounds_and_rejects_foreign_or_non_audio_links() {
        let s = parse(PAGE);
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!(s[0].name, "Rock & Roll 'n' ya");
        assert_eq!(s[0].media, "/media/sounds/huss.mp3");
        assert_eq!(s[0].color, [7, 32, 255]);
        assert_eq!(s[1].name, "Señora");
    }

    #[test]
    fn urls_are_encoded() {
        assert_eq!(
            listing_url(&Query::Search("qué risa&x".into()), 2),
            "https://www.myinstants.com/es/search/?name=qu%C3%A9%20risa%26x&page=2"
        );
        assert_eq!(
            listing_url(&Query::Category("anime & manga".into()), 0),
            "https://www.myinstants.com/es/categories/anime%20%26%20manga/?page=1"
        );
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("/media/sounds/con.mp3"), "mi_con.mp3");
        assert_eq!(file_name("/media/sounds/a b%20c.MP3"), "mi_a_b_20c.mp3");
        assert!(file_name(&format!("/media/sounds/{}.mp3", "x".repeat(500))).len() < 100);
    }

    #[test]
    fn unescape_leaves_loose_ampersands() {
        assert_eq!(unescape("a & b &unknown; &amp;"), "a & b &unknown; &");
    }

    #[test]
    fn download_rejects_urls_outside_media_folder() {
        let s = OnlineSound {
            name: "x".into(),
            media: "/es/add/x.mp3".into(),
            color: [0; 3],
        };
        assert!(matches!(
            download(&s, &std::env::temp_dir()),
            Err(OnlineError::BadUrl)
        ));
    }

    /// Talks to the real site: `cargo test -p audioflow-soundboard -- --ignored`.
    #[test]
    #[ignore = "necesita Internet"]
    fn live_search_page_and_download() {
        let dir = std::env::temp_dir().join(format!("af-online-{}", std::process::id()));
        for q in [
            Query::Popular,
            Query::Recent,
            Query::Search("bruh".into()),
            Query::Category("anime & manga".into()),
        ] {
            let l = list(&q, 1).expect("list");
            assert!(l.len() > 10, "{q:?}: {}", l.len());
        }
        assert!(list(&Query::Search("zzzqqqxxxyyy".into()), 1)
            .expect("no results")
            .is_empty());
        let s = &list(&Query::Search("bruh".into()), 1).expect("list")[0];
        let p = download(s, &dir).expect("download");
        let pcm = decode::decode_all(&p, 60.0)
            .expect("decode")
            .expect("short");
        assert!(pcm.iter().any(|v| v.abs() > 0.01), "silent download");
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
