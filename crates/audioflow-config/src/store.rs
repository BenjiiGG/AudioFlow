use audioflow_i18n::{tr, trf};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{AppConfig, CONFIG_VERSION};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{}", tr!("no se pudo determinar la carpeta de configuración del usuario"))]
    NoConfigDir,
    #[error("{}", trf!("error de E/S en {path}: {source}", path = .path.display(), source = .source))]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{}", trf!("JSON inválido: {0}", .0))]
    Json(#[from] serde_json::Error),
    #[error("{}", trf!("la versión de configuración {0} es más nueva que la soportada ({CONFIG_VERSION})", .0))]
    TooNew(u32),
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> ConfigError + '_ {
    move |source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Where a load came from, so the UI can tell the user when a backup was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadSource {
    Main,
    Backup,
    Defaults,
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    dir: PathBuf,
}

impl ConfigStore {
    /// `%APPDATA%\AudioFlow\AudioFlow\config` on Windows.
    pub fn default_location() -> Result<Self, ConfigError> {
        let dirs = directories::ProjectDirs::from("", "AudioFlow", "AudioFlow")
            .ok_or(ConfigError::NoConfigDir)?;
        Ok(Self::at(dirs.config_dir()))
    }

    /// Everything under one folder chosen by the user (portable copy, tests).
    pub fn in_data_dir(root: &Path) -> Self {
        Self::at(root.join("config"))
    }

    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn main_path(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    pub fn backup_path(&self) -> PathBuf {
        self.dir.join("config.json.bak")
    }

    fn tmp_path(&self) -> PathBuf {
        self.dir.join("config.json.tmp")
    }

    /// Loads config, falling back to the backup and then defaults. Never fails
    /// because of a corrupt file; only returns `Err` for "too new" versions so we
    /// never silently overwrite a newer AudioFlow's settings.
    pub fn load(&self) -> Result<(AppConfig, LoadSource), ConfigError> {
        match read_file(&self.main_path()) {
            Ok(Some(cfg)) => {
                self.keep_original_of_older_version();
                return Ok((cfg, LoadSource::Main));
            }
            Ok(None) => {}
            Err(ConfigError::TooNew(v)) => return Err(ConfigError::TooNew(v)),
            Err(e) => {
                tracing::warn!("{}", trf!("config principal ilegible ({e}); se conserva y se intenta la copia de seguridad"));
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let _ = fs::copy(
                    self.main_path(),
                    self.dir.join(format!("config.json.corrupt-{ts}")),
                );
                if let Ok(Some(cfg)) = read_file(&self.backup_path()) {
                    return Ok((cfg, LoadSource::Backup));
                }
            }
        }
        Ok((AppConfig::default(), LoadSource::Defaults))
    }

    /// Before a file from an older version is upgraded, keeps an untouched copy
    /// (`config.v1.json`…) so that version can be used again.
    fn keep_original_of_older_version(&self) {
        let version = fs::read(self.main_path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .map(|v| v.get("version").and_then(Value::as_u64).unwrap_or(0));
        if let Some(v) = version.filter(|v| *v < u64::from(CONFIG_VERSION)) {
            let copy = self.dir.join(format!("config.v{v}.json"));
            if !copy.exists() {
                if let Err(e) = fs::copy(self.main_path(), &copy) {
                    tracing::warn!("{}", trf!("no se pudo guardar {}: {e}", copy.display()));
                }
            }
        }
    }

    /// Atomically writes `cfg`, keeping the previous valid file as backup.
    pub fn save(&self, cfg: &AppConfig) -> Result<(), ConfigError> {
        fs::create_dir_all(&self.dir).map_err(io_err(&self.dir))?;
        let json = serde_json::to_vec_pretty(cfg)?;
        let tmp = self.tmp_path();
        {
            let mut f = File::create(&tmp).map_err(io_err(&tmp))?;
            f.write_all(&json).map_err(io_err(&tmp))?;
            f.sync_all().map_err(io_err(&tmp))?;
        }
        let main = self.main_path();
        // Only back up a file that actually parses, so a corrupt main file can
        // never overwrite the last good backup.
        if matches!(read_file(&main), Ok(Some(_))) {
            fs::copy(&main, self.backup_path()).map_err(io_err(&main))?;
        }
        // std::fs::rename uses MoveFileExW(MOVEFILE_REPLACE_EXISTING) on Windows.
        fs::rename(&tmp, &main).map_err(io_err(&main))?;
        Ok(())
    }

    /// Exports a single profile (or whole config) to a user-chosen path.
    pub fn export_to(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
        let json = serde_json::to_vec_pretty(cfg)?;
        fs::write(path, json).map_err(io_err(path))
    }

    /// Imports and validates a config file (runs migrations + normalization).
    pub fn import_from(path: &Path) -> Result<AppConfig, ConfigError> {
        read_file(path)?.ok_or_else(|| ConfigError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, tr!("no existe")),
        })
    }
}

fn read_file(path: &Path) -> Result<Option<AppConfig>, ConfigError> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ConfigError::Io {
                path: path.to_path_buf(),
                source: e,
            })
        }
    };
    let value: Value = serde_json::from_slice(&bytes)?;
    let value = migrate(value)?;
    let mut cfg: AppConfig = serde_json::from_value(value)?;
    cfg.normalize();
    Ok(Some(cfg))
}

/// Upgrades raw JSON from any older schema version to [`CONFIG_VERSION`].
pub fn migrate(mut v: Value) -> Result<Value, ConfigError> {
    let version = v.get("version").and_then(Value::as_u64).unwrap_or(0) as u32;
    if version > CONFIG_VERSION {
        return Err(ConfigError::TooNew(version));
    }
    if version == 0 {
        // v0 (pre-release prototype) stored a single graph at the top level.
        if let Some(obj) = v.as_object_mut() {
            if let Some(graph) = obj.remove("graph") {
                obj.insert(
                    "profiles".into(),
                    serde_json::json!([{ "name": "Normal", "graph": graph }]),
                );
                obj.insert("active_profile".into(), Value::from(0));
            }
            obj.insert("version".into(), Value::from(1));
        }
    }
    if version < 2 {
        // v1 only knew "record while Discord is open": it becomes a rule that
        // behaves the same.
        if let Some(rec) = v.get_mut("recording").and_then(Value::as_object_mut) {
            if rec.remove("auto_discord") == Some(Value::Bool(true)) {
                rec.insert(
                    "rules".into(),
                    serde_json::json!([{
                        "id": 1,
                        "name": tr!("Mientras Discord esté abierto"),
                        "enabled": true,
                        "conditions": [{ "AppRunning": { "exe": "Discord.exe" } }],
                    }]),
                );
                rec.insert("notice_accepted".into(), Value::Bool(true));
            }
        }
        if let Some(obj) = v.as_object_mut() {
            obj.insert("version".into(), Value::from(2));
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_routing::Graph;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("audioflow-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn save_and_load_roundtrip_creates_backup() {
        let store = ConfigStore::at(temp_dir("roundtrip"));
        assert_eq!(store.load().expect("load").1, LoadSource::Defaults);
        let mut cfg = AppConfig::default();
        cfg.ui.advanced_mode = true;
        store.save(&cfg).expect("save1");
        cfg.engine.block_frames = 128;
        store.save(&cfg).expect("save2");
        let (loaded, src) = store.load().expect("load");
        assert_eq!(src, LoadSource::Main);
        assert_eq!(loaded, cfg);
        assert!(store.backup_path().exists());
        let _ = fs::remove_dir_all(store.dir());
    }

    #[test]
    fn corrupt_main_falls_back_to_backup() {
        let store = ConfigStore::at(temp_dir("corrupt"));
        let mut cfg = AppConfig::default();
        store.save(&cfg).expect("save1");
        cfg.ui.advanced_mode = true;
        store.save(&cfg).expect("save2"); // backup = first save
        fs::write(store.main_path(), b"{ not json").expect("corrupt");
        let (loaded, src) = store.load().expect("load");
        assert_eq!(src, LoadSource::Backup);
        assert!(!loaded.ui.advanced_mode);
        let _ = fs::remove_dir_all(store.dir());
    }

    #[test]
    fn migrates_v0_single_graph() {
        let v0 = serde_json::json!({ "graph": Graph::default_layout() });
        let cfg: AppConfig = serde_json::from_value(migrate(v0).expect("migrate")).expect("parse");
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.profiles.len(), 1);
        assert_eq!(cfg.profiles[0].graph.inputs.len(), 8);
    }

    #[test]
    fn v1_discord_recording_becomes_a_rule_and_the_original_is_kept() {
        use crate::{Condition, TrackSelection};
        let store = ConfigStore::at(temp_dir("v1"));
        fs::create_dir_all(store.dir()).expect("dir");
        let old = r#"{ "version": 1, "recording": { "auto_discord": true, "max_gb": 33.0, "folder": "D:\\Audio" } }"#;
        fs::write(store.main_path(), old).expect("v1");
        let (cfg, src) = store.load().expect("load");
        assert_eq!(src, LoadSource::Main);
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.recording.max_gb, 33.0);
        assert_eq!(cfg.recording.folder, PathBuf::from("D:\\Audio"));
        let r = &cfg.recording.rules[0];
        assert!(r.enabled && r.tracks == TrackSelection::RecordBus && r.pre_s == 0.0);
        assert_eq!(
            r.conditions,
            [Condition::AppRunning {
                exe: "Discord.exe".into()
            }]
        );
        assert!(!cfg.recording.replay.enabled);
        store.save(&cfg).expect("save");
        assert_eq!(store.load().expect("again").0, cfg);
        let kept = fs::read_to_string(store.dir().join("config.v1.json")).expect("copy");
        assert_eq!(kept, old, "the original stays available");
        let _ = fs::remove_dir_all(store.dir());

        let off = serde_json::json!({ "version": 1, "recording": { "auto_discord": false } });
        let cfg: AppConfig = serde_json::from_value(migrate(off).expect("migrate")).expect("parse");
        assert!(cfg.recording.rules.is_empty(), "nothing records by default");
    }

    #[test]
    fn refuses_newer_versions() {
        assert!(matches!(
            migrate(serde_json::json!({ "version": 999 })),
            Err(ConfigError::TooNew(999))
        ));
    }

    #[test]
    fn invalid_engine_values_are_sanitized() {
        let mut cfg = AppConfig::default();
        cfg.engine.block_frames = 333;
        cfg.engine.sample_rate = 12345;
        cfg.active_profile = 99;
        cfg.normalize();
        assert_eq!(cfg.engine.block_frames, 256);
        assert_eq!(cfg.engine.sample_rate, 48_000);
        assert_eq!(cfg.active_profile, 0);
    }
}
