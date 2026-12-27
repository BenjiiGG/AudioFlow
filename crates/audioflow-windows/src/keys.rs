//! Reads keys the GUI toolkit cannot tell apart while a hotkey is being assigned.
//!
//! egui reports the numeric pad as ordinary digits, so its keys (and F13–F24,
//! which macro keys usually send) are read from Windows directly. Only polled
//! while the user is assigning a hotkey.

use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_ALT: i32 = 0x12;

/// `(virtual key, name understood by the hotkey parser)`. The numeric pad Enter
/// is left out on purpose: Windows does not distinguish it from the main Enter.
fn special_keys() -> impl Iterator<Item = (i32, String)> {
    let pad = (0..=9).map(|n| (0x60 + n, format!("Numpad{n}")));
    let ops = [
        (0x6A, "NumpadMultiply"),
        (0x6B, "NumpadAdd"),
        (0x6D, "NumpadSubtract"),
        (0x6E, "NumpadDecimal"),
        (0x6F, "NumpadDivide"),
    ];
    let f = (13..=24).map(|n| (0x7C + n - 13, format!("F{n}")));
    pad.chain(ops.map(|(vk, n)| (vk, n.to_string()))).chain(f)
}

fn state(vk: i32) -> u16 {
    // SAFETY: no pointers involved; any virtual key code is accepted.
    unsafe { GetAsyncKeyState(vk) as u16 }
}

fn down(vk: i32) -> bool {
    state(vk) & 0x8000 != 0
}

/// Forgets presses made before the assignment started.
pub fn flush() {
    for (vk, _) in special_keys() {
        let _ = state(vk);
    }
}

/// Numeric pad / F13–F24 key pressed since the last call, with its modifiers
/// (e.g. `Ctrl+Numpad5`). Quick taps between two calls are not missed.
pub fn pressed() -> Option<String> {
    let (_, name) = special_keys().filter(|(vk, _)| state(*vk) != 0).last()?;
    let mut s = String::new();
    for (vk, m) in [
        (VK_CONTROL, "Ctrl+"),
        (VK_ALT, "Alt+"),
        (VK_SHIFT, "Shift+"),
    ] {
        if down(vk) {
            s.push_str(m);
        }
    }
    Some(s + &name)
}

/// Whether any of these keys is still held down.
pub fn any_down() -> bool {
    special_keys().any(|(vk, _)| down(vk))
}
