use alacritty_terminal::term::TermMode;
use gpui::{Keystroke, Modifiers, MouseButton};

pub const IS_MAC: bool = cfg!(target_os = "macos");

fn mac_shortcut(keystroke: &Keystroke) -> Option<Vec<u8>> {
    let m = &keystroke.modifiers;
    if !IS_MAC || m.control || m.shift {
        return None;
    }
    let key = keystroke.key.as_str();
    if m.alt && !m.platform {
        return match key {
            "left" => Some(b"\x1bb".to_vec()),
            "right" => Some(b"\x1bf".to_vec()),
            _ => None,
        };
    }
    if m.platform && !m.alt {
        return match key {
            "left" => Some(b"\x01".to_vec()),
            "right" => Some(b"\x05".to_vec()),
            "backspace" => Some(b"\x15".to_vec()),
            _ => None,
        };
    }
    None
}

pub fn is_clear_shortcut(keystroke: &Keystroke) -> bool {
    let m = &keystroke.modifiers;
    IS_MAC && m.platform && !m.control && !m.alt && !m.shift && keystroke.key == "k"
}

pub fn is_text_input(keystroke: &Keystroke) -> bool {
    let m = &keystroke.modifiers;
    !m.control
        && !m.alt
        && !m.platform
        && !m.function
        && keystroke
            .key_char
            .as_deref()
            .is_some_and(|text| !text.chars().any(char::is_control))
}

pub fn bytes_for(keystroke: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    if let Some(bytes) = mac_shortcut(keystroke) {
        return Some(bytes);
    }
    let m = &keystroke.modifiers;
    if m.platform {
        return None;
    }
    let key = keystroke.key.as_str();
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let cursor = |final_byte: char| {
        Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{final_byte}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        })
    };
    let tilde = |code: u8| {
        Some(if modifier > 1 {
            format!("\x1b[{code};{modifier}~").into_bytes()
        } else {
            format!("\x1b[{code}~").into_bytes()
        })
    };
    let function = |final_byte: char| {
        Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{final_byte}").into_bytes()
        } else {
            format!("\x1bO{final_byte}").into_bytes()
        })
    };
    let meta = |bytes: &[u8]| {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if m.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        Some(out)
    };
    match key {
        "up" => return cursor('A'),
        "down" => return cursor('B'),
        "right" => return cursor('C'),
        "left" => return cursor('D'),
        "home" => return cursor('H'),
        "end" => return cursor('F'),
        "insert" => return tilde(2),
        "delete" => return tilde(3),
        "pageup" => return tilde(5),
        "pagedown" => return tilde(6),
        "f1" => return function('P'),
        "f2" => return function('Q'),
        "f3" => return function('R'),
        "f4" => return function('S'),
        "f5" => return tilde(15),
        "f6" => return tilde(17),
        "f7" => return tilde(18),
        "f8" => return tilde(19),
        "f9" => return tilde(20),
        "f10" => return tilde(21),
        "f11" => return tilde(23),
        "f12" => return tilde(24),
        "enter" => return meta(b"\r"),
        "escape" => return meta(b"\x1b"),
        "tab" if m.shift => return Some(b"\x1b[Z".to_vec()),
        "tab" => return meta(b"\t"),
        "backspace" if m.control => return meta(b"\x08"),
        "backspace" => return meta(b"\x7f"),
        _ => {}
    }
    if m.control {
        let ch = if key == "space" {
            ' '
        } else {
            let mut chars = key.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            ch
        };
        let code = match ch.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            ' ' | '@' | '2' => 0,
            '[' | '3' => 27,
            '\\' | '4' => 28,
            ']' | '5' => 29,
            '^' | '6' => 30,
            '_' | '-' | '/' | '7' => 31,
            '8' => 127,
            _ => return None,
        };
        return meta(&[code]);
    }
    if m.alt && IS_MAC {
        let text = if key == "space" {
            " ".to_owned()
        } else if m.shift {
            key.to_uppercase()
        } else {
            key.to_owned()
        };
        if text.chars().count() == 1 {
            return meta(text.as_bytes());
        }
    }
    let text = keystroke.key_char.as_deref().or(match key {
        "space" => Some(" "),
        _ => None,
    })?;
    Some(text.as_bytes().to_vec())
}

pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{}\x1b[201~", text.replace("\x1b[201~", "")).into_bytes()
    } else {
        text.into_bytes()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wheel {
    Report(Vec<u8>),
    Scrollback(i32),
    Ignored,
}

pub fn wheel(lines: i32, row: usize, col: usize, mode: TermMode) -> Wheel {
    if lines == 0 {
        return Wheel::Ignored;
    }
    if mode.intersects(TermMode::MOUSE_MODE) {
        let button: u8 = if lines > 0 { 64 } else { 65 };
        let report = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes()
        } else {
            let cell = |n: usize| u8::try_from(n.min(222) + 33).unwrap_or(255);
            vec![0x1b, b'[', b'M', button + 32, cell(col), cell(row)]
        };
        return Wheel::Report(report.repeat(lines.unsigned_abs() as usize));
    }
    if mode.contains(TermMode::ALT_SCREEN) {
        return Wheel::Ignored;
    }
    Wheel::Scrollback(lines)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Press(MouseButton),
    Release(MouseButton),
    Drag(MouseButton),
    Move,
}

pub fn reports_pointer(mode: TermMode, modifiers: &Modifiers) -> bool {
    let forced_selection = !IS_MAC && modifiers.shift;
    mode.intersects(TermMode::MOUSE_MODE) && !forced_selection
}

pub fn mouse_report(
    pointer: Pointer,
    row: usize,
    col: usize,
    modifiers: &Modifiers,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let wanted = match pointer {
        Pointer::Press(_) | Pointer::Release(_) => TermMode::MOUSE_MODE,
        Pointer::Drag(_) => TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        Pointer::Move => TermMode::MOUSE_MOTION,
    };
    if !mode.intersects(wanted) {
        return None;
    }
    let button = |button: MouseButton| match button {
        MouseButton::Left => Some(0u8),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    };
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let code = match pointer {
        Pointer::Press(pressed) => button(pressed)?,
        Pointer::Release(released) if sgr => button(released)?,
        Pointer::Release(_) => 3,
        Pointer::Drag(held) => button(held)? + 32,
        Pointer::Move => 35,
    };
    let code = code
        + if modifiers.shift { 4 } else { 0 }
        + if modifiers.alt { 8 } else { 0 }
        + if modifiers.control { 16 } else { 0 };
    if sgr {
        let end = if matches!(pointer, Pointer::Release(_)) {
            'm'
        } else {
            'M'
        };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    let cell = |n: usize| u8::try_from(n.min(222) + 33).unwrap_or(255);
    Some(vec![0x1b, b'[', b'M', code + 32, cell(col), cell(row)])
}
