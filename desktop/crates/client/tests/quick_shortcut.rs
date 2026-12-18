use minicode_app_client::rules::quick_shortcut::{
    QUICK_COMPOSER_DEFAULT_SHORTCUT, canonical_shortcut, is_global_shortcut, is_shortcut,
    quick_shortcut_label, stored_quick_shortcut,
};

#[test]
fn a_shortcut_needs_a_primary_modifier_and_no_repeats() {
    assert!(!is_shortcut("Shift+Space"));
    assert!(!is_shortcut("Command+Command+Space"));
    assert!(!is_shortcut("Command+MetaLeft"));
    assert!(!is_shortcut("Command+F25"));
    assert!(is_shortcut("Command+KeyK"));
    assert!(is_shortcut("Control+KeyK"));
    assert!(is_shortcut("Option+KeyK"));
}

#[test]
fn option_chords_are_shortcuts_but_never_os_wide_hotkeys() {
    assert!(!is_global_shortcut("Option+KeyK"));
    assert!(is_global_shortcut("Control+Option+KeyK"));
    assert_eq!(
        stored_quick_shortcut(Some("Option+KeyK")),
        QUICK_COMPOSER_DEFAULT_SHORTCUT,
        "a stored chord the OS can't hold falls back to the default"
    );
    assert_eq!(stored_quick_shortcut(Some("Control+KeyJ")), "Control+KeyJ");
    assert_eq!(stored_quick_shortcut(None), QUICK_COMPOSER_DEFAULT_SHORTCUT);
}

#[test]
fn a_chord_reads_in_mac_glyphs_and_stores_in_one_modifier_order() {
    assert_eq!(quick_shortcut_label("Command+Option+KeyK"), "⌘⌥K");
    assert_eq!(
        quick_shortcut_label(QUICK_COMPOSER_DEFAULT_SHORTCUT),
        "⌘⇧Space"
    );
    assert_eq!(quick_shortcut_label("Control+Digit2"), "⌃2");
    assert_eq!(
        canonical_shortcut("Shift+Option+Command+KeyK").as_deref(),
        Some("Command+Option+Shift+KeyK")
    );
    assert_eq!(canonical_shortcut("Shift+KeyK"), None);
}

#[test]
fn a_recorded_key_becomes_the_accelerator_react_stores() {
    use minicode_app_client::rules::quick_shortcut::{HeldModifiers, shortcut_of_key};
    let held = |command, control, option, shift| HeldModifiers {
        command,
        control,
        option,
        shift,
    };
    assert_eq!(
        shortcut_of_key("space", held(true, false, false, true)).as_deref(),
        Some("Command+Shift+Space")
    );
    assert_eq!(
        shortcut_of_key("k", held(false, true, true, false)).as_deref(),
        Some("Control+Option+KeyK")
    );
    assert_eq!(
        shortcut_of_key("1", held(true, false, false, false)).as_deref(),
        Some("Command+Digit1")
    );
    assert_eq!(
        shortcut_of_key("f12", held(true, false, false, false)).as_deref(),
        Some("Command+F12")
    );
    assert_eq!(
        shortcut_of_key("k", held(false, false, false, true)),
        None,
        "Shift alone is not a shortcut"
    );
    assert_eq!(
        shortcut_of_key("f25", held(true, false, false, false)),
        None,
        "a key the panel cannot register is refused"
    );
}
