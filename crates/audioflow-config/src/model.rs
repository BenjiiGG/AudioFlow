use audioflow_i18n::tr;
use std::collections::BTreeMap;

use audioflow_routing::Graph;
use serde::{Deserialize, Serialize};

use crate::recording::RecordingSettings;

/// Current on-disk schema version. Bump together with a migration in `store.rs`.
pub const CONFIG_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Language {
    /// The one Windows uses.
    #[default]
    Auto,
    Spanish,
    English,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSettings {
    /// Internal processing sample rate.
    pub sample_rate: u32,
    /// Internal processing block in frames (64, 128, 256, 512, 1024). This is NOT
    /// the WASAPI device period, which each device negotiates on its own.
    pub block_frames: usize,
    /// Ask WASAPI for the smallest shared-mode period (IAudioClient3) when supported.
    pub low_latency_devices: bool,
    /// Extra safety margin kept in each device ring buffer, in engine blocks.
    pub buffer_margin_blocks: usize,
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            block_frames: 256,
            low_latency_devices: true,
            buffer_margin_blocks: 2,
        }
    }
}

impl EngineSettings {
    pub const BLOCK_SIZES: [usize; 5] = [64, 128, 256, 512, 1024];
    pub const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 96_000, 192_000];

    /// Clamps values coming from a hand-edited or imported file.
    pub fn sanitized(&self) -> Self {
        Self {
            sample_rate: if Self::SAMPLE_RATES.contains(&self.sample_rate) {
                self.sample_rate
            } else {
                48_000
            },
            block_frames: if Self::BLOCK_SIZES.contains(&self.block_frames) {
                self.block_frames
            } else {
                256
            },
            low_latency_devices: self.low_latency_devices,
            buffer_margin_blocks: self.buffer_margin_blocks.clamp(1, 16),
        }
    }
}

/// User metadata about a Windows endpoint. Keyed by endpoint ID in [`DeviceSettings`].
/// Aliases are internal to AudioFlow and never renamed in Windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DeviceMeta {
    pub alias: Option<String>,
    /// `false` hides the device from AudioFlow pickers and prevents opening it.
    pub disabled: bool,
    pub group: Option<String>,
    /// Last known friendly name (to show something useful when unplugged).
    pub last_name: String,
}

/// Manually declared virtual-cable pair (render end → capture end), used when the
/// automatic pairing heuristic cannot decide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualPair {
    pub render_id: String,
    pub capture_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DeviceSettings {
    pub meta: BTreeMap<String, DeviceMeta>,
    pub manual_pairs: Vec<ManualPair>,
}

impl DeviceSettings {
    pub fn alias_or<'a>(&'a self, id: &str, fallback: &'a str) -> &'a str {
        self.meta
            .get(id)
            .and_then(|m| m.alias.as_deref())
            .filter(|a| !a.is_empty())
            .unwrap_or(fallback)
    }

    pub fn is_disabled(&self, id: &str) -> bool {
        self.meta.get(id).is_some_and(|m| m.disabled)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub theme: ThemeMode,
    pub language: Language,
    pub accent: [u8; 3],
    pub advanced_mode: bool,
    /// Closing the main window hides it to the system tray (audio keeps running)
    /// instead of quitting.
    pub run_in_background: bool,
    pub start_minimized: bool,
    pub setup_completed: bool,
    /// Page shown when the app was last used (restored at startup).
    pub last_page: String,
    /// Keep the mixer docked on top while browsing the other pages.
    pub pin_mixer: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            language: Language::Auto,
            accent: [94, 129, 255],
            advanced_mode: false,
            run_in_background: true,
            start_minimized: false,
            setup_completed: false,
            last_page: String::new(),
            pin_mixer: false,
        }
    }
}

/// One soundboard entry. Files are referenced, never copied or modified
/// (trimming/fades are applied at playback: non-destructive).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundDef {
    pub id: u32,
    pub name: String,
    /// Emoji shown before the name (may be empty).
    pub icon: String,
    pub path: std::path::PathBuf,
    pub category: String,
    pub color: [u8; 3],
    pub favorite: bool,
    pub volume_db: f32,
    pub looped: bool,
    pub fade_in_ms: f32,
    pub fade_out_ms: f32,
    /// Non-destructive trim, seconds from the start (0 = file start).
    pub start_s: f32,
    /// Non-destructive trim end in seconds (0 = file end).
    pub end_s: f32,
    /// Global hotkey, e.g. "Ctrl+Alt+1" (empty = none).
    pub hotkey: String,
}

impl Default for SoundDef {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            icon: String::new(),
            path: Default::default(),
            category: String::new(),
            color: [80, 110, 200],
            favorite: false,
            volume_db: 0.0,
            looped: false,
            fade_in_ms: 0.0,
            fade_out_ms: 30.0,
            start_s: 0.0,
            end_s: 0.0,
            hotkey: String::new(),
        }
    }
}

/// Actions that can be bound to a global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HotkeyAction {
    ToggleMicMute,
    PushToTalk,
    PushToMute,
    Panic,
    StopSoundboard,
    ShowWindow,
    PlayerPlayPause,
    PlayerNext,
    NextProfile,
    QuickMixer,
    ToggleSoundKeys,
    RecordStart,
    RecordPause,
    RecordStop,
    RecordMarker,
    SaveReplay,
    SuspendRules,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 17] = [
        HotkeyAction::QuickMixer,
        HotkeyAction::ToggleMicMute,
        HotkeyAction::PushToTalk,
        HotkeyAction::PushToMute,
        HotkeyAction::Panic,
        HotkeyAction::StopSoundboard,
        HotkeyAction::ToggleSoundKeys,
        HotkeyAction::ShowWindow,
        HotkeyAction::PlayerPlayPause,
        HotkeyAction::PlayerNext,
        HotkeyAction::NextProfile,
        HotkeyAction::RecordStart,
        HotkeyAction::RecordPause,
        HotkeyAction::RecordStop,
        HotkeyAction::RecordMarker,
        HotkeyAction::SaveReplay,
        HotkeyAction::SuspendRules,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HotkeyAction::ToggleMicMute => tr!("Silenciar / activar micrófono"),
            HotkeyAction::PushToTalk => tr!("Pulsar para hablar (mantener)"),
            HotkeyAction::PushToMute => tr!("Pulsar para silenciar (mantener)"),
            HotkeyAction::Panic => tr!("Pánico: cortar envíos virtuales"),
            HotkeyAction::StopSoundboard => tr!("Detener todos los sonidos"),
            HotkeyAction::ShowWindow => tr!("Mostrar AudioFlow"),
            HotkeyAction::PlayerPlayPause => tr!("Reproductor: reproducir / pausa"),
            HotkeyAction::PlayerNext => tr!("Reproductor: siguiente"),
            HotkeyAction::NextProfile => tr!("Cambiar al siguiente perfil"),
            HotkeyAction::QuickMixer => tr!("Abrir el mezclador rápido"),
            HotkeyAction::ToggleSoundKeys => tr!("Activar / desactivar las teclas de sonidos"),
            HotkeyAction::RecordStart => tr!("Grabación: empezar"),
            HotkeyAction::RecordPause => tr!("Grabación: pausar / reanudar"),
            HotkeyAction::RecordStop => tr!("Grabación: detener"),
            HotkeyAction::RecordMarker => tr!("Grabación: poner un marcador"),
            HotkeyAction::SaveReplay => tr!("Replay Buffer: guardar lo último"),
            HotkeyAction::SuspendRules => tr!("Suspender / reanudar las grabaciones automáticas"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeySettings {
    /// Global hotkeys per action; empty string = unbound.
    pub bindings: BTreeMap<String, String>,
}

impl HotkeySettings {
    fn key(a: HotkeyAction) -> String {
        format!("{a:?}")
    }

    pub fn get(&self, a: HotkeyAction) -> &str {
        self.bindings
            .get(&Self::key(a))
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn set(&mut self, a: HotkeyAction, keys: String) {
        self.bindings.insert(Self::key(a), keys);
    }
}

impl Default for HotkeySettings {
    /// Conservative defaults on Ctrl+Alt, rarely used by other programs.
    fn default() -> Self {
        let mut s = Self {
            bindings: BTreeMap::new(),
        };
        s.set(HotkeyAction::ToggleMicMute, "Ctrl+Alt+M".into());
        s.set(HotkeyAction::Panic, "Ctrl+Alt+P".into());
        s.set(HotkeyAction::StopSoundboard, "Ctrl+Alt+S".into());
        s
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundboardSettings {
    pub sounds: Vec<SoundDef>,
    pub next_id: u32,
    /// Maximum simultaneous sounds (oldest is cut when exceeded).
    pub max_voices: usize,
    pub master_db: f32,
    /// Whether the per-sound global hotkeys are active. Turning them off gives
    /// the keys (e.g. the numeric pad) back to other programs.
    pub hotkeys_enabled: bool,
    /// Files of the `sonidos` folder removed from the board but kept on disk:
    /// the folder scan must not add them again.
    pub ignored: Vec<std::path::PathBuf>,
}

impl Default for SoundboardSettings {
    fn default() -> Self {
        Self {
            sounds: Vec::new(),
            next_id: 0,
            max_voices: 16,
            master_db: 0.0,
            hotkeys_enabled: true,
            ignored: Vec::new(),
        }
    }
}

impl SoundboardSettings {
    pub fn add(&mut self, mut s: SoundDef) -> u32 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        while self.sounds.iter().any(|x| x.id == self.next_id) {
            self.next_id = self.next_id.wrapping_add(1).max(1);
        }
        s.id = self.next_id;
        self.sounds.push(s);
        self.next_id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerSettings {
    pub playlist: Vec<std::path::PathBuf>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub volume_db: f32,
    /// Fade-out / fade-in applied at track boundaries.
    pub fade_ms: f32,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            playlist: Vec::new(),
            shuffle: false,
            repeat: RepeatMode::All,
            volume_db: 0.0,
            fade_ms: 800.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub graph: Graph,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Normal".into(),
            graph: Graph::default_layout(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub engine: EngineSettings,
    pub devices: DeviceSettings,
    pub ui: UiSettings,
    pub profiles: Vec<Profile>,
    pub active_profile: usize,
    pub soundboard: SoundboardSettings,
    pub player: PlayerSettings,
    pub hotkeys: HotkeySettings,
    pub recording: RecordingSettings,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            engine: EngineSettings::default(),
            devices: DeviceSettings::default(),
            ui: UiSettings::default(),
            profiles: vec![Profile::default()],
            active_profile: 0,
            soundboard: SoundboardSettings::default(),
            player: PlayerSettings::default(),
            hotkeys: HotkeySettings::default(),
            recording: RecordingSettings::default(),
        }
    }
}

impl AppConfig {
    /// Ensures invariants after loading/importing (at least one profile, index in range).
    pub fn normalize(&mut self) {
        if self.profiles.is_empty() {
            self.profiles.push(Profile::default());
        }
        if self.active_profile >= self.profiles.len() {
            self.active_profile = 0;
        }
        self.engine = self.engine.sanitized();
        self.recording.sanitize();
        self.version = CONFIG_VERSION;
    }

    pub fn graph(&self) -> &Graph {
        &self.profiles[self.active_profile.min(self.profiles.len() - 1)].graph
    }

    pub fn graph_mut(&mut self) -> &mut Graph {
        let i = self.active_profile.min(self.profiles.len() - 1);
        &mut self.profiles[i].graph
    }
}
