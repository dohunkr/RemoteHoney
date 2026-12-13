use std::collections::HashSet;
use std::sync::Mutex;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};

static PRESSED_KEYS: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
static PRESSED_BUTTONS: Mutex<u8> = Mutex::new(0);

/// Injects pure relative mouse deltas (never MOUSEEVENTF_ABSOLUTE) so FPS cameras
/// like PUBG rotate 360 degrees without hitting screen edges.
pub fn inject_mouse_delta(dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn inject_mouse_button(button: u8, down: bool) {
    if let Ok(mut mask) = PRESSED_BUTTONS.lock() {
        let bit = 1u8.checked_shl(button as u32).unwrap_or(0);
        if down {
            *mask |= bit;
        } else {
            *mask &= !bit;
        }
    }
    let flag = match (button, down) {
        (0, true) => MOUSEEVENTF_LEFTDOWN,
        (0, false) => MOUSEEVENTF_LEFTUP,
        (1, true) => MOUSEEVENTF_MIDDLEDOWN,
        (1, false) => MOUSEEVENTF_MIDDLEUP,
        (2, true) => MOUSEEVENTF_RIGHTDOWN,
        (2, false) => MOUSEEVENTF_RIGHTUP,
        _ => return,
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: flag,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn inject_mouse_wheel(dy: i32) {
    if dy == 0 {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: dy as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

const fn fnv1a32(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut hash: u32 = 0x811c9dc5;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u32;
        hash = hash.wrapping_mul(0x01000193);
        i += 1;
    }
    hash
}

fn map_code_hash_to_scancode(code_hash: u32) -> Option<(u16, bool)> {
    const fn h(s: &str) -> u32 {
        fnv1a32(s)
    }
    match code_hash {
        x if x == h("Escape") => Some((0x01, false)),
        x if x == h("Digit1") => Some((0x02, false)),
        x if x == h("Digit2") => Some((0x03, false)),
        x if x == h("Digit3") => Some((0x04, false)),
        x if x == h("Digit4") => Some((0x05, false)),
        x if x == h("Digit5") => Some((0x06, false)),
        x if x == h("Digit6") => Some((0x07, false)),
        x if x == h("Digit7") => Some((0x08, false)),
        x if x == h("Digit8") => Some((0x09, false)),
        x if x == h("Digit9") => Some((0x0A, false)),
        x if x == h("Digit0") => Some((0x0B, false)),
        x if x == h("Backspace") => Some((0x0E, false)),
        x if x == h("Tab") => Some((0x0F, false)),
        x if x == h("KeyQ") => Some((0x10, false)),
        x if x == h("KeyW") => Some((0x11, false)),
        x if x == h("KeyE") => Some((0x12, false)),
        x if x == h("KeyR") => Some((0x13, false)),
        x if x == h("KeyT") => Some((0x14, false)),
        x if x == h("KeyY") => Some((0x15, false)),
        x if x == h("KeyU") => Some((0x16, false)),
        x if x == h("KeyI") => Some((0x17, false)),
        x if x == h("KeyO") => Some((0x18, false)),
        x if x == h("KeyP") => Some((0x19, false)),
        x if x == h("Enter") => Some((0x1C, false)),
        x if x == h("ControlLeft") => Some((0x1D, false)),
        x if x == h("KeyA") => Some((0x1E, false)),
        x if x == h("KeyS") => Some((0x1F, false)),
        x if x == h("KeyD") => Some((0x20, false)),
        x if x == h("KeyF") => Some((0x21, false)),
        x if x == h("KeyG") => Some((0x22, false)),
        x if x == h("KeyH") => Some((0x23, false)),
        x if x == h("KeyJ") => Some((0x24, false)),
        x if x == h("KeyK") => Some((0x25, false)),
        x if x == h("KeyL") => Some((0x26, false)),
        x if x == h("ShiftLeft") => Some((0x2A, false)),
        x if x == h("KeyZ") => Some((0x2C, false)),
        x if x == h("KeyX") => Some((0x2D, false)),
        x if x == h("KeyC") => Some((0x2E, false)),
        x if x == h("KeyV") => Some((0x2F, false)),
        x if x == h("KeyB") => Some((0x30, false)),
        x if x == h("KeyN") => Some((0x31, false)),
        x if x == h("KeyM") => Some((0x32, false)),
        x if x == h("ShiftRight") => Some((0x36, false)),
        x if x == h("AltLeft") => Some((0x38, false)),
        x if x == h("Space") => Some((0x39, false)),
        x if x == h("ControlRight") => Some((0x1D, true)),
        x if x == h("AltRight") => Some((0x38, true)),
        x if x == h("F1") => Some((0x3B, false)),
        x if x == h("F2") => Some((0x3C, false)),
        x if x == h("F3") => Some((0x3D, false)),
        x if x == h("F4") => Some((0x3E, false)),
        x if x == h("ArrowUp") => Some((0x48, true)),
        x if x == h("ArrowLeft") => Some((0x4B, true)),
        x if x == h("ArrowRight") => Some((0x4D, true)),
        x if x == h("ArrowDown") => Some((0x50, true)),
        _ => None,
    }
}

pub fn inject_key_hash(code_hash: u32, down: bool) {
    let Some((scan, extended)) = map_code_hash_to_scancode(code_hash) else {
        return;
    };
    if let Ok(mut guard) = PRESSED_KEYS.lock() {
        let set = guard.get_or_insert_with(HashSet::new);
        if down {
            set.insert(code_hash);
        } else {
            set.remove(&code_hash);
        }
    }
    send_scancode(scan, extended, down);
}

fn send_scancode(scan: u16, extended: bool, down: bool) {
    let mut flags = KEYEVENTF_SCANCODE;
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }

    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: Default::default(),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Releases all held keys and mouse buttons on disconnect/unlock so modifier keys never stick.
pub fn release_all_inputs() {
    if let Ok(mut guard) = PRESSED_KEYS.lock() {
        if let Some(set) = guard.as_mut() {
            let keys: Vec<u32> = set.drain().collect();
            for h in keys {
                if let Some((scan, ext)) = map_code_hash_to_scancode(h) {
                    send_scancode(scan, ext, false);
                }
            }
        }
    }
    // Safety release for modifier keys
    for (scan, ext) in [
        (0x1Du16, false),
        (0x1D, true),
        (0x2A, false),
        (0x36, false),
        (0x38, false),
        (0x38, true),
    ] {
        send_scancode(scan, ext, false);
    }

    if let Ok(mut mask) = PRESSED_BUTTONS.lock() {
        let m = *mask;
        *mask = 0;
        if (m & 1) != 0 {
            inject_mouse_button(0, false);
        }
        if (m & 2) != 0 {
            inject_mouse_button(1, false);
        }
        if (m & 4) != 0 {
            inject_mouse_button(2, false);
        }
    }
}
