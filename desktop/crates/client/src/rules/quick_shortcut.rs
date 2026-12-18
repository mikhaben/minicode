pub const QUICK_COMPOSER_DEFAULT_SHORTCUT: &str = "Command+Shift+Space";
pub const QUICK_COMPOSER_ENABLED_KEY: &str = "monocode.quickComposerEnabled";
pub const QUICK_COMPOSER_ENABLED_DEFAULT: bool = true;
pub const QUICK_COMPOSER_SHORTCUT_KEY: &str = "monocode.quickComposerShortcut";

const SYMBOLS: [(&str, &str); 25] = [
    ("Space", "Space"),
    ("Backquote", "`"),
    ("Backslash", "\\"),
    ("BracketLeft", "["),
    ("BracketRight", "]"),
    ("Comma", ","),
    ("Equal", "="),
    ("Minus", "-"),
    ("Period", "."),
    ("Quote", "'"),
    ("Semicolon", ";"),
    ("Slash", "/"),
    ("ArrowUp", "↑"),
    ("ArrowDown", "↓"),
    ("ArrowLeft", "←"),
    ("ArrowRight", "→"),
    ("Enter", "Return"),
    ("NumpadEnter", "Return"),
    ("Tab", "Tab"),
    ("Backspace", "Delete"),
    ("Delete", "Delete Forward"),
    ("Home", "Home"),
    ("End", "End"),
    ("PageUp", "Page Up"),
    ("PageDown", "Page Down"),
];

const PRIMARY_MODIFIERS: [&str; 3] = ["Command", "Control", "Option"];
const MODIFIER_ORDER: [&str; 4] = ["Command", "Control", "Option", "Shift"];
const MAC_MODIFIERS: [(&str, &str); 4] = [
    ("Command", "⌘"),
    ("Control", "⌃"),
    ("Option", "⌥"),
    ("Shift", "⇧"),
];

fn symbol(code: &str) -> Option<&'static str> {
    SYMBOLS
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, label)| *label)
}

fn single(rest: &str, valid: impl Fn(char) -> bool) -> bool {
    let mut chars = rest.chars();
    matches!((chars.next(), chars.next()), (Some(first), None) if valid(first))
}

pub fn supported_code(code: &str) -> bool {
    if let Some(rest) = code.strip_prefix("Key") {
        return single(rest, |c| c.is_ascii_uppercase());
    }
    if let Some(rest) = code.strip_prefix("Digit") {
        return single(rest, |c| c.is_ascii_digit());
    }
    if let Some(number) = code
        .strip_prefix('F')
        .filter(|rest| !rest.starts_with('0'))
        .and_then(|rest| rest.parse::<u8>().ok())
    {
        return (1..=24).contains(&number);
    }
    symbol(code).is_some()
}

fn split(value: &str) -> (Vec<&str>, &str) {
    let mut parts: Vec<&str> = value.split('+').collect();
    let code = parts.pop().unwrap_or_default();
    (parts, code)
}

pub fn is_shortcut(value: &str) -> bool {
    let (modifiers, code) = split(value);
    if code.is_empty() || !supported_code(code) {
        return false;
    }
    let unique = modifiers
        .iter()
        .enumerate()
        .all(|(index, part)| !modifiers[..index].contains(part));
    !modifiers.is_empty()
        && modifiers.len() <= 4
        && unique
        && modifiers
            .iter()
            .any(|part| PRIMARY_MODIFIERS.contains(part))
        && modifiers.iter().all(|part| MODIFIER_ORDER.contains(part))
}

pub fn is_global_shortcut(value: &str) -> bool {
    is_shortcut(value)
        && split(value)
            .0
            .iter()
            .any(|part| matches!(*part, "Command" | "Control"))
}

pub fn canonical_shortcut(value: &str) -> Option<String> {
    if !is_shortcut(value) {
        return None;
    }
    let (modifiers, code) = split(value);
    let mut parts: Vec<&str> = MODIFIER_ORDER
        .into_iter()
        .filter(|part| modifiers.contains(part))
        .collect();
    parts.push(code);
    Some(parts.join("+"))
}

pub fn stored_quick_shortcut(stored: Option<&str>) -> String {
    stored
        .filter(|value| is_global_shortcut(value))
        .unwrap_or(QUICK_COMPOSER_DEFAULT_SHORTCUT)
        .to_owned()
}

fn code_label(code: &str) -> String {
    code.strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
        .or_else(|| symbol(code))
        .unwrap_or(code)
        .to_owned()
}

pub fn quick_shortcut_label(value: &str) -> String {
    let (modifiers, code) = split(value);
    let code = if code.is_empty() { "Space" } else { code };
    let prefix: String = modifiers
        .iter()
        .filter_map(|part| {
            MAC_MODIFIERS
                .iter()
                .find(|(name, _)| name == part)
                .map(|(_, glyph)| *glyph)
        })
        .collect();
    format!("{prefix}{}", code_label(code))
}

const KEY_CODES: [(&str, &str); 24] = [
    ("space", "Space"),
    ("`", "Backquote"),
    ("\\", "Backslash"),
    ("[", "BracketLeft"),
    ("]", "BracketRight"),
    (",", "Comma"),
    ("=", "Equal"),
    ("-", "Minus"),
    (".", "Period"),
    ("'", "Quote"),
    (";", "Semicolon"),
    ("/", "Slash"),
    ("up", "ArrowUp"),
    ("down", "ArrowDown"),
    ("left", "ArrowLeft"),
    ("right", "ArrowRight"),
    ("enter", "Enter"),
    ("tab", "Tab"),
    ("backspace", "Backspace"),
    ("delete", "Delete"),
    ("home", "Home"),
    ("end", "End"),
    ("pageup", "PageUp"),
    ("pagedown", "PageDown"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldModifiers {
    pub command: bool,
    pub control: bool,
    pub option: bool,
    pub shift: bool,
}

fn key_code(key: &str) -> Option<String> {
    let mut chars = key.chars();
    if let (Some(first), None) = (chars.next(), chars.next()) {
        if first.is_ascii_lowercase() {
            return Some(format!("Key{}", first.to_ascii_uppercase()));
        }
        if first.is_ascii_digit() {
            return Some(format!("Digit{first}"));
        }
    }
    if let Some(number) = key.strip_prefix('f').filter(|rest| !rest.is_empty()) {
        return Some(format!("F{number}"));
    }
    KEY_CODES
        .iter()
        .find(|(known, _)| *known == key)
        .map(|(_, code)| (*code).to_owned())
}

pub fn shortcut_of_key(key: &str, held: HeldModifiers) -> Option<String> {
    let code = key_code(key)?;
    let parts: Vec<&str> = [
        (held.command, "Command"),
        (held.control, "Control"),
        (held.option, "Option"),
        (held.shift, "Shift"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .chain(std::iter::once(code.as_str()))
    .collect();
    canonical_shortcut(&parts.join("+"))
}
