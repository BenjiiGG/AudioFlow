//! System tray icon (notification area) with a context menu.
//!
//! Events arrive on the Win32 message loop thread; they are forwarded through a
//! channel and a repaint request so `App::logic` handles them even while the
//! main window is hidden.

use audioflow_i18n::tr;
use std::sync::mpsc::{channel, Receiver};

use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    ToggleMicMute,
    TogglePanic,
    StopSounds,
    QuickMixer,
    Profile(usize),
    Record,
    SaveReplay,
    SuspendRules,
    Quit,
}

/// What the icon, its tooltip and its menu show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrayState {
    pub mic_muted: bool,
    pub panic: bool,
    /// "grabando", "grabación en pausa"…
    pub recording: Option<&'static str>,
    pub replay: bool,
    /// There are automatic rules enabled.
    pub rules: bool,
    pub rules_suspended: bool,
}

pub struct Tray {
    icon: TrayIcon,
    rx: Receiver<TrayAction>,
    items: Items,
    accent: [u8; 3],
    shown: Option<TrayState>,
    /// The icon is the one for recording.
    red: bool,
    profiles_sig: String,
    ids: std::sync::Arc<std::sync::Mutex<Vec<(MenuId, TrayAction)>>>,
}

/// Entries that change with the state of the application.
#[derive(Clone)]
struct Items {
    mute: CheckMenuItem,
    panic: CheckMenuItem,
    record: MenuItem,
    replay: MenuItem,
    suspend: CheckMenuItem,
}

/// 32×32 RGBA app icon: accent disc with a white centre (◉), red while recording.
pub fn icon_rgba(accent: [u8; 3], recording: bool) -> (Vec<u8>, u32, u32) {
    let n = 32u32;
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    let c = (n as f32 - 1.0) / 2.0;
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let outer = (15.5 - d).clamp(0.0, 1.0);
            let inner = (6.0 - d).clamp(0.0, 1.0);
            let ring = ((d - 10.0).clamp(0.0, 1.0)) * outer;
            let (r, g, b) = if inner > 0.0 {
                if recording {
                    (235, 40, 40)
                } else {
                    (255, 255, 255)
                }
            } else {
                (accent[0], accent[1], accent[2])
            };
            let a = (inner.max(ring) * 255.0) as u8;
            px.extend_from_slice(&[r, g, b, a]);
        }
    }
    (px, n, n)
}

fn build_menu(profiles: &[String], active: usize, it: &Items) -> (Menu, Vec<(MenuId, TrayAction)>) {
    let menu = Menu::new();
    let mut ids = Vec::new();
    let show = MenuItem::new(tr!("Abrir AudioFlow"), true, None);
    let quick = MenuItem::new(tr!("Mezclador rápido"), true, None);
    let stop = MenuItem::new(tr!("Detener todos los sonidos"), true, None);
    let quit = MenuItem::new(tr!("Salir completamente"), true, None);
    let sub = Submenu::new(tr!("Perfil"), true);
    for (i, name) in profiles.iter().enumerate() {
        let item = CheckMenuItem::new(name, true, i == active, None);
        ids.push((item.id().clone(), TrayAction::Profile(i)));
        let _ = sub.append(&item);
    }
    ids.push((show.id().clone(), TrayAction::Show));
    ids.push((quick.id().clone(), TrayAction::QuickMixer));
    ids.push((it.mute.id().clone(), TrayAction::ToggleMicMute));
    ids.push((it.panic.id().clone(), TrayAction::TogglePanic));
    ids.push((it.record.id().clone(), TrayAction::Record));
    ids.push((it.replay.id().clone(), TrayAction::SaveReplay));
    ids.push((it.suspend.id().clone(), TrayAction::SuspendRules));
    ids.push((stop.id().clone(), TrayAction::StopSounds));
    ids.push((quit.id().clone(), TrayAction::Quit));
    let _ = menu.append_items(&[
        &show,
        &quick,
        &PredefinedMenuItem::separator(),
        &it.mute,
        &it.panic,
        &stop,
        &sub,
        &PredefinedMenuItem::separator(),
        &it.record,
        &it.replay,
        &it.suspend,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    (menu, ids)
}

impl Tray {
    pub fn new(
        ctx: &egui::Context,
        accent: [u8; 3],
        profiles: &[String],
        active: usize,
    ) -> Result<Self, String> {
        let (rgba, w, h) = icon_rgba(accent, false);
        let icon = tray_icon::Icon::from_rgba(rgba, w, h).map_err(|e| e.to_string())?;
        let items = Items {
            mute: CheckMenuItem::new(mute_text(), true, false, None),
            panic: CheckMenuItem::new(panic_text(), true, false, None),
            record: MenuItem::new(record_text(false), true, None),
            replay: MenuItem::new(replay_text(), false, None),
            suspend: CheckMenuItem::new(suspend_text(), false, false, None),
        };
        let (menu, ids) = build_menu(profiles, active, &items);
        let ids = std::sync::Arc::new(std::sync::Mutex::new(ids));
        let (tx, rx) = channel();

        let (tx1, ctx1) = (tx.clone(), ctx.clone());
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            let show = matches!(
                e,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if show {
                let _ = tx1.send(TrayAction::Show);
                ctx1.request_repaint();
            }
        }));
        let (ids2, ctx2) = (ids.clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let action = ids2
                .lock()
                .ok()
                .and_then(|ids| ids.iter().find(|(id, _)| *id == e.id).map(|(_, a)| *a));
            if let Some(a) = action {
                let _ = tx.send(a);
                ctx2.request_repaint();
            }
        })));

        let icon = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("AudioFlow")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            icon,
            rx,
            items,
            accent,
            shown: None,
            red: false,
            profiles_sig: signature(profiles, active),
            ids,
        })
    }

    pub fn poll(&self) -> Vec<TrayAction> {
        self.rx.try_iter().collect()
    }

    /// Keeps the menu, icon and tooltip in sync with the app state.
    pub fn sync(&mut self, st: &TrayState, profiles: &[String], active: usize) {
        let sig = signature(profiles, active);
        if sig != self.profiles_sig {
            self.profiles_sig = sig;
            // Everything again, in case it is the language that changed.
            let it = &self.items;
            it.mute.set_text(mute_text());
            it.panic.set_text(panic_text());
            it.replay.set_text(replay_text());
            it.suspend.set_text(suspend_text());
            self.shown = None;
            let (menu, ids) = build_menu(profiles, active, &self.items);
            if let Ok(mut g) = self.ids.lock() {
                *g = ids;
            }
            self.icon.set_menu(Some(Box::new(menu)));
        }
        // Clicking a check item toggles it by itself: always restate them.
        let it = &self.items;
        for (item, on) in [
            (&it.mute, st.mic_muted),
            (&it.panic, st.panic),
            (&it.suspend, st.rules_suspended),
        ] {
            if item.is_checked() != on {
                item.set_checked(on);
            }
        }
        if self.shown == Some(*st) {
            return;
        }
        it.record.set_text(record_text(st.recording.is_some()));
        it.replay.set_enabled(st.replay);
        it.suspend.set_enabled(st.rules || st.rules_suspended);
        if self.red != st.recording.is_some() {
            self.red = st.recording.is_some();
            let (rgba, w, h) = icon_rgba(self.accent, st.recording.is_some());
            if let Ok(i) = tray_icon::Icon::from_rgba(rgba, w, h) {
                let _ = self.icon.set_icon(Some(i));
            }
        }
        let _ = self.icon.set_tooltip(Some(tooltip(st)));
        self.shown = Some(*st);
    }
}

fn record_text(recording: bool) -> &'static str {
    if recording {
        tr!("Detener la grabación")
    } else {
        tr!("Grabar ahora")
    }
}

fn mute_text() -> &'static str {
    tr!("Micrófono silenciado")
}

fn panic_text() -> &'static str {
    tr!("Pánico (envíos virtuales cortados)")
}

fn replay_text() -> &'static str {
    tr!("Guardar lo último (Replay Buffer)")
}

fn suspend_text() -> &'static str {
    tr!("Suspender grabaciones automáticas")
}

/// Changes when the menu has to be made again.
fn signature(profiles: &[String], active: usize) -> String {
    format!("{profiles:?}{active}{}", audioflow_i18n::index())
}

fn tooltip(st: &TrayState) -> String {
    let mut v = Vec::new();
    v.extend(st.panic.then_some(tr!("PÁNICO: envíos virtuales cortados")));
    v.extend(st.recording);
    v.extend(st.mic_muted.then_some(tr!("micrófono silenciado")));
    v.extend(st.replay.then_some(tr!("Replay Buffer activo")));
    if v.is_empty() {
        "AudioFlow".into()
    } else {
        format!("AudioFlow — {}", v.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_and_icon_tell_when_it_records() {
        let mut st = TrayState::default();
        assert_eq!(tooltip(&st), "AudioFlow");
        st.recording = Some("grabando");
        st.replay = true;
        assert_eq!(tooltip(&st), "AudioFlow — grabando · Replay Buffer activo");
        assert_ne!(icon_rgba([1, 2, 3], true), icon_rgba([1, 2, 3], false));
    }
}
