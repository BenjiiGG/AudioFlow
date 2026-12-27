//! System-wide hotkeys (RegisterHotKey via `global-hotkey`).
//!
//! Hotkeys are registered on the UI thread (which runs the Win32 message loop)
//! and released when [`Hotkeys`] is dropped or re-applied. Conflicts are
//! reported both for duplicates inside AudioFlow and for combinations another
//! program already owns (Windows refuses the registration).

use audioflow_i18n::{tr, trf};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::mpsc::{channel, Receiver};

use audioflow_config::{AppConfig, HotkeyAction};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Action(HotkeyAction),
    Sound(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyHit {
    pub target: Target,
    pub pressed: bool,
}

pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    by_id: HashMap<u32, Target>,
    rx: Receiver<GlobalHotKeyEvent>,
    /// Problems per binding text, shown in the UI.
    pub errors: HashMap<String, String>,
    applied_sig: String,
}

fn bindings(cfg: &AppConfig) -> Vec<(String, Target)> {
    let mut v: Vec<(String, Target)> = HotkeyAction::ALL
        .iter()
        .map(|a| (cfg.hotkeys.get(*a).trim().to_string(), Target::Action(*a)))
        .collect();
    if cfg.soundboard.hotkeys_enabled {
        v.extend(
            cfg.soundboard
                .sounds
                .iter()
                .map(|s| (s.hotkey.trim().to_string(), Target::Sound(s.id))),
        );
    }
    v.retain(|(k, _)| !k.is_empty());
    v
}

/// Normalised form used to detect duplicates ("ctrl+alt+m" == "Alt+Ctrl+M").
fn parse(keys: &str) -> Result<HotKey, String> {
    HotKey::from_str(keys).map_err(|e| trf!("combinación no válida: {e}"))
}

impl Hotkeys {
    pub fn new(ctx: &egui::Context) -> Result<Self, String> {
        let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            let _ = tx.send(e);
            ctx.request_repaint();
        }));
        Ok(Self {
            manager,
            registered: Vec::new(),
            by_id: HashMap::new(),
            rx,
            errors: HashMap::new(),
            applied_sig: String::new(),
        })
    }

    /// Releases every key while the user assigns a new one, so pressing a key
    /// already in use is seen by the editor instead of firing its action.
    pub fn suspend(&mut self) {
        if !self.registered.is_empty() {
            let _ = self.manager.unregister_all(&self.registered);
            self.registered.clear();
            self.by_id.clear();
        }
        self.applied_sig.clear();
    }

    pub fn is_suspended(&self) -> bool {
        self.applied_sig.is_empty()
    }

    /// (Re)registers all bindings if they changed since the last call.
    pub fn apply(&mut self, cfg: &AppConfig) {
        let list = bindings(cfg);
        let sig = format!("{list:?}");
        if sig == self.applied_sig {
            return;
        }
        self.applied_sig = sig;
        let _ = self.manager.unregister_all(&self.registered);
        self.registered.clear();
        self.by_id.clear();
        self.errors.clear();
        for (keys, target) in list {
            let hk = match parse(&keys) {
                Ok(h) => h,
                Err(e) => {
                    self.errors.insert(keys, e);
                    continue;
                }
            };
            if self.by_id.contains_key(&hk.id()) {
                self.errors.insert(
                    keys,
                    tr!("ya está asignada a otra acción de AudioFlow").into(),
                );
                continue;
            }
            match self.manager.register(hk) {
                Ok(()) => {
                    self.registered.push(hk);
                    self.by_id.insert(hk.id(), target);
                }
                Err(e) => {
                    tracing::warn!("{}", trf!("atajo {keys} no registrado: {e}"));
                    self.errors
                        .insert(keys, tr!("otra aplicación ya usa esta combinación").into());
                }
            }
        }
    }

    pub fn poll(&self) -> Vec<HotkeyHit> {
        self.rx
            .try_iter()
            .filter_map(|e| {
                self.by_id.get(&e.id).map(|t| HotkeyHit {
                    target: *t,
                    pressed: e.state == HotKeyState::Pressed,
                })
            })
            .collect()
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        let _ = self.manager.unregister_all(&self.registered);
    }
}

/// Outcome of one frame of waiting for a key.
pub enum Capture {
    Cancelled,
    Keys(String),
}

/// Looks for the key the user is pressing while assigning a hotkey.
pub fn capture(ui: &egui::Ui) -> Option<Capture> {
    // First, because egui would report numeric pad keys as plain digits.
    #[cfg(windows)]
    if let Some(keys) = audioflow_windows::keys::pressed() {
        return parse(&keys).ok().map(|_| Capture::Keys(keys));
    }
    ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } => Some(Capture::Cancelled),
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => from_egui(*modifiers, *key).map(Capture::Keys),
            _ => None,
        })
    })
}

/// Gives `keys` to `target` (empty = none), taking them away from whoever had
/// them. Returns the name of the previous owner.
pub fn assign(cfg: &mut AppConfig, target: Target, keys: &str) -> Option<String> {
    let wanted = parse(keys).ok().map(|h| h.id());
    let same = |k: &str| wanted.is_some() && parse(k.trim()).ok().map(|h| h.id()) == wanted;
    let mut previous = None;
    for a in HotkeyAction::ALL {
        if Target::Action(a) == target {
            cfg.hotkeys.set(a, keys.to_string());
        } else if same(cfg.hotkeys.get(a)) {
            cfg.hotkeys.set(a, String::new());
            previous = Some(a.label().to_string());
        }
    }
    for s in cfg.soundboard.sounds.iter_mut() {
        if Target::Sound(s.id) == target {
            s.hotkey = keys.to_string();
        } else if same(&s.hotkey) {
            s.hotkey.clear();
            previous = Some(s.name.clone());
        }
    }
    previous
}

/// Short text for a key on a button: "Ctrl+Numpad5" → "Ctrl+Num 5".
pub fn pretty(keys: &str) -> String {
    [
        ("NumpadMultiply", "Num *"),
        ("NumpadAdd", "Num +"),
        ("NumpadSubtract", "Num -"),
        ("NumpadDecimal", "Num ."),
        ("NumpadDivide", "Num /"),
        ("Numpad", "Num "),
    ]
    .iter()
    .fold(keys.trim().to_string(), |s, (a, b)| s.replace(a, b))
}

/// Builds a hotkey string ("Ctrl+Alt+M") from an egui key press, or None if the
/// press has no modifier (bare keys would hijack normal typing system-wide;
/// function keys are allowed alone).
pub fn from_egui(mods: egui::Modifiers, key: egui::Key) -> Option<String> {
    let name = key.name();
    let is_fn =
        name.len() >= 2 && name.starts_with('F') && name[1..].chars().all(|c| c.is_ascii_digit());
    if !(mods.ctrl || mods.alt || is_fn) {
        return None;
    }
    let mut s = String::new();
    if mods.ctrl {
        s.push_str("Ctrl+");
    }
    if mods.alt {
        s.push_str("Alt+");
    }
    if mods.shift {
        s.push_str("Shift+");
    }
    s.push_str(name);
    parse(&s).ok().map(|_| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalises() {
        assert_eq!(
            parse("Ctrl+Alt+M").map(|h| h.id()),
            parse("alt+ctrl+m").map(|h| h.id())
        );
        assert!(parse("Ctrl+Alt+").is_err());
    }

    #[test]
    fn egui_presses_require_modifier_except_function_keys() {
        assert_eq!(from_egui(egui::Modifiers::NONE, egui::Key::M), None);
        assert_eq!(
            from_egui(
                egui::Modifiers {
                    ctrl: true,
                    alt: true,
                    ..Default::default()
                },
                egui::Key::M
            )
            .as_deref(),
            Some("Ctrl+Alt+M")
        );
        assert_eq!(
            from_egui(egui::Modifiers::NONE, egui::Key::F9).as_deref(),
            Some("F9")
        );
    }

    #[test]
    fn numeric_pad_and_macro_keys_are_distinct_from_digits() {
        let id = |k: &str| parse(k).expect(k).id();
        for k in [
            "Numpad5",
            "Ctrl+Numpad5",
            "NumpadAdd",
            "NumpadDivide",
            "F13",
            "F24",
        ] {
            assert_ne!(id(k), id("5"), "{k}");
        }
        assert_eq!(pretty("Ctrl+Numpad5"), "Ctrl+Num 5");
        assert_eq!(pretty("NumpadAdd"), "Num +");
    }

    #[test]
    fn assigning_a_used_key_moves_it() {
        let mut cfg = AppConfig::default();
        let add = |cfg: &mut AppConfig, name: &str| {
            cfg.soundboard.add(audioflow_config::SoundDef {
                name: name.into(),
                ..Default::default()
            })
        };
        let (a, b) = (add(&mut cfg, "a"), add(&mut cfg, "b"));
        assert_eq!(assign(&mut cfg, Target::Sound(a), "Numpad1"), None);
        assert_eq!(
            assign(&mut cfg, Target::Sound(b), "numpad1").as_deref(),
            Some("a")
        );
        assert_eq!(cfg.soundboard.sounds[0].hotkey, "");
        assert_eq!(cfg.soundboard.sounds[1].hotkey, "numpad1");
        // Taking a key from an action works too; clearing affects only its owner.
        assert!(assign(&mut cfg, Target::Sound(a), "Alt+Ctrl+M").is_some());
        assert_eq!(cfg.hotkeys.get(HotkeyAction::ToggleMicMute), "");
        assert_eq!(assign(&mut cfg, Target::Sound(a), ""), None);
        assert_eq!(cfg.soundboard.sounds[1].hotkey, "numpad1");
    }

    #[test]
    fn sound_keys_can_be_switched_off() {
        let mut cfg = AppConfig::default();
        let id = cfg.soundboard.add(Default::default());
        assign(&mut cfg, Target::Sound(id), "Numpad1");
        assert!(bindings(&cfg).iter().any(|(_, t)| *t == Target::Sound(id)));
        cfg.soundboard.hotkeys_enabled = false;
        assert!(!bindings(&cfg).iter().any(|(_, t)| *t == Target::Sound(id)));
    }

    /// Real key presses through Windows. Ignored by default because it injects
    /// keys into the session: `cargo test -p audioflow-ui --lib real_keys -- --ignored`.
    #[test]
    #[ignore = "pulsa teclas de verdad"]
    #[cfg(windows)]
    fn real_keys_fire_their_sound() {
        use std::time::{Duration, Instant};
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            keybd_event, KEYEVENTF_KEYUP, VIRTUAL_KEY,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, PeekMessageW, MSG, PM_REMOVE,
        };

        fn tap(vk: VIRTUAL_KEY) {
            // SAFETY: plain key injection, no pointers.
            unsafe {
                keybd_event(vk.0 as u8, 0, Default::default(), 0);
                std::thread::sleep(Duration::from_millis(30));
                keybd_event(vk.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            }
        }
        fn hits(h: &Hotkeys) -> Vec<HotkeyHit> {
            let (t, mut out) = (Instant::now(), Vec::new());
            while t.elapsed() < Duration::from_millis(400) {
                let mut m = MSG::default();
                // SAFETY: standard message pump on this thread.
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                out.extend(h.poll().into_iter().filter(|h| h.pressed));
                std::thread::sleep(Duration::from_millis(5));
            }
            out
        }

        let ctx = egui::Context::default();
        let mut cfg = AppConfig::default();
        cfg.hotkeys.bindings.clear();
        let pad = cfg.soundboard.add(Default::default());
        let g = cfg.soundboard.add(Default::default());
        assign(&mut cfg, Target::Sound(pad), "Numpad9");
        assign(&mut cfg, Target::Sound(g), "F18");
        let mut h = Hotkeys::new(&ctx).expect("hotkeys");
        h.apply(&cfg);
        // Only press keys we own, so nothing leaks into other programs.
        assert!(h.errors.is_empty(), "{:?}", h.errors);

        tap(VIRTUAL_KEY(0x69));
        let pressed = hits(&h);
        assert_eq!(pressed.len(), 1);
        assert_eq!(pressed[0].target, Target::Sound(pad));
        tap(VIRTUAL_KEY(0x81));
        assert_eq!(hits(&h)[0].target, Target::Sound(g));

        // While assigning, the key is seen by the editor and fires nothing.
        h.suspend();
        audioflow_windows::keys::flush();
        tap(VIRTUAL_KEY(0x81));
        assert_eq!(audioflow_windows::keys::pressed().as_deref(), Some("F18"));
        assert_eq!(audioflow_windows::keys::pressed(), None);
        assert!(hits(&h).is_empty());

        // Afterwards everything works again.
        h.apply(&cfg);
        tap(VIRTUAL_KEY(0x81));
        assert_eq!(hits(&h).len(), 1);
    }
    #[test]
    fn default_bindings_are_valid() {
        let cfg = AppConfig::default();
        for (k, _) in bindings(&cfg) {
            assert!(parse(&k).is_ok(), "{k}");
        }
    }
}
