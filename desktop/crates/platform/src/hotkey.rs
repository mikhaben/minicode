use minicode_app_client::rules::quick_shortcut::is_global_shortcut;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub key_code: u32,
    pub modifiers: u32,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HotkeyError {
    #[error("{0} is not a shortcut this Mac can register")]
    Unsupported(String),
    #[error("macOS refused {shortcut} (status {status}); another app may hold it")]
    Refused { shortcut: String, status: i32 },
    #[error("global shortcuts exist on macOS only")]
    NotMacos,
}

const COMMAND: u32 = 0x0100;
const SHIFT: u32 = 0x0200;
const OPTION: u32 = 0x0800;
const CONTROL: u32 = 0x1000;

const LETTERS: [(char, u32); 26] = [
    ('A', 0x00),
    ('B', 0x0B),
    ('C', 0x08),
    ('D', 0x02),
    ('E', 0x0E),
    ('F', 0x03),
    ('G', 0x05),
    ('H', 0x04),
    ('I', 0x22),
    ('J', 0x26),
    ('K', 0x28),
    ('L', 0x25),
    ('M', 0x2E),
    ('N', 0x2D),
    ('O', 0x1F),
    ('P', 0x23),
    ('Q', 0x0C),
    ('R', 0x0F),
    ('S', 0x01),
    ('T', 0x11),
    ('U', 0x20),
    ('V', 0x09),
    ('W', 0x0D),
    ('X', 0x07),
    ('Y', 0x10),
    ('Z', 0x06),
];

const DIGITS: [u32; 10] = [0x1D, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];

const FUNCTION_KEYS: [u32; 20] = [
    0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A,
    0x40, 0x4F, 0x50, 0x5A,
];

const NAMED: [(&str, u32); 25] = [
    ("Space", 0x31),
    ("Backquote", 0x32),
    ("Backslash", 0x2A),
    ("BracketLeft", 0x21),
    ("BracketRight", 0x1E),
    ("Comma", 0x2B),
    ("Equal", 0x18),
    ("Minus", 0x1B),
    ("Period", 0x2F),
    ("Quote", 0x27),
    ("Semicolon", 0x29),
    ("Slash", 0x2C),
    ("ArrowUp", 0x7E),
    ("ArrowDown", 0x7D),
    ("ArrowLeft", 0x7B),
    ("ArrowRight", 0x7C),
    ("Enter", 0x24),
    ("NumpadEnter", 0x4C),
    ("Tab", 0x30),
    ("Backspace", 0x33),
    ("Delete", 0x75),
    ("Home", 0x73),
    ("End", 0x77),
    ("PageUp", 0x74),
    ("PageDown", 0x79),
];

fn key_code(code: &str) -> Option<u32> {
    if let Some(letter) = code.strip_prefix("Key") {
        let mut chars = letter.chars();
        let (Some(letter), None) = (chars.next(), chars.next()) else {
            return None;
        };
        return LETTERS
            .iter()
            .find(|(known, _)| *known == letter)
            .map(|(_, key)| *key);
    }
    if let Some(digit) = code.strip_prefix("Digit") {
        let digit: usize = digit.parse().ok().filter(|digit| *digit < 10)?;
        return DIGITS.get(digit).copied();
    }
    if let Some(number) = code
        .strip_prefix('F')
        .and_then(|rest| rest.parse::<usize>().ok())
    {
        return number
            .checked_sub(1)
            .and_then(|index| FUNCTION_KEYS.get(index))
            .copied();
    }
    NAMED
        .iter()
        .find(|(name, _)| *name == code)
        .map(|(_, key)| *key)
}

pub fn chord(shortcut: &str) -> Result<Chord, HotkeyError> {
    let unsupported = || HotkeyError::Unsupported(shortcut.to_owned());
    if !is_global_shortcut(shortcut) {
        return Err(unsupported());
    }
    let mut parts: Vec<&str> = shortcut.split('+').collect();
    let code = parts.pop().ok_or_else(unsupported)?;
    let modifiers = parts.iter().fold(0, |mask, part| {
        mask | match *part {
            "Command" => COMMAND,
            "Shift" => SHIFT,
            "Option" => OPTION,
            "Control" => CONTROL,
            _ => 0,
        }
    });
    Ok(Chord {
        key_code: key_code(code).ok_or_else(unsupported)?,
        modifiers,
    })
}

pub struct GlobalHotkey {
    #[cfg(target_os = "macos")]
    _registration: crate::macos_hotkey::Registration,
}

pub fn register(
    shortcut: &str,
    on_press: impl Fn() + 'static,
) -> Result<GlobalHotkey, HotkeyError> {
    let chord = chord(shortcut)?;
    #[cfg(target_os = "macos")]
    return crate::macos_hotkey::register(shortcut, chord, Box::new(on_press)).map(
        |registration| GlobalHotkey {
            _registration: registration,
        },
    );
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (chord, on_press);
        Err(HotkeyError::NotMacos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_shortcut_maps_to_command_shift_space() {
        assert_eq!(
            chord("Command+Shift+Space"),
            Ok(Chord {
                key_code: 0x31,
                modifiers: COMMAND | SHIFT
            })
        );
    }

    #[test]
    fn letters_digits_and_function_keys_map_to_their_mac_key_codes() {
        let code = |shortcut: &str| chord(shortcut).map(|chord| chord.key_code);
        assert_eq!(code("Control+KeyK"), Ok(0x28));
        assert_eq!(code("Command+Digit0"), Ok(0x1D));
        assert_eq!(code("Command+Digit5"), Ok(0x17));
        assert_eq!(code("Command+F1"), Ok(0x7A));
        assert_eq!(code("Command+F20"), Ok(0x5A));
        assert_eq!(
            code("Command+F21"),
            Err(HotkeyError::Unsupported("Command+F21".into())),
            "a Mac keyboard has no F21, so the shortcut is refused aloud, not silently dropped"
        );
    }

    #[test]
    fn an_option_only_chord_is_never_registered_globally() {
        assert_eq!(
            chord("Option+KeyK"),
            Err(HotkeyError::Unsupported("Option+KeyK".into()))
        );
        assert_eq!(
            chord("Control+Option+KeyK").map(|chord| chord.modifiers),
            Ok(CONTROL | OPTION)
        );
    }
}
