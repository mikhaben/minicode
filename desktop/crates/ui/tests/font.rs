use minicode_ui::font::{SYSTEM_MONO, mono_font, terminal_font};

fn names(families: &[&str]) -> Vec<String> {
    families.iter().map(|family| (*family).to_owned()).collect()
}

fn fallbacks(font: &gpui::Font) -> Vec<String> {
    font.fallbacks
        .as_ref()
        .map(|fallbacks| fallbacks.fallback_list().to_vec())
        .unwrap_or_default()
}

fn no_fontconfig() -> Option<String> {
    panic!("fontconfig is asked only when no family of the stack is installed")
}

#[test]
fn the_first_installed_family_of_react_s_stack_leads_and_the_rest_follow_in_order() {
    let installed = names(&["Liberation Mono", "Menlo", "Helvetica", "JetBrainsMono NFM"]);
    let font = terminal_font(&installed, no_fontconfig);
    assert_eq!(font.family.as_ref(), "JetBrainsMono NFM");
    assert_eq!(fallbacks(&font), ["Menlo", "Liberation Mono"]);
}

#[test]
fn an_icon_only_nerd_font_never_leads_since_it_has_no_letters() {
    let installed = names(&["Symbols Nerd Font Mono", "Liberation Mono"]);
    let font = terminal_font(&installed, no_fontconfig);
    assert_eq!(font.family.as_ref(), "Liberation Mono");
    assert_eq!(fallbacks(&font), ["Symbols Nerd Font Mono"]);
}

#[test]
fn without_a_listed_family_fontconfig_s_monospace_leads_as_in_webkitgtk() {
    let installed = names(&["DejaVu Sans", "DejaVu Sans Mono", "Symbols Nerd Font Mono"]);
    let font = terminal_font(&installed, || Some("DejaVu Sans Mono".into()));
    assert_eq!(font.family.as_ref(), "DejaVu Sans Mono");
    assert_eq!(fallbacks(&font), ["Symbols Nerd Font Mono"]);
}

#[test]
fn without_fontconfig_its_default_monospace_preference_leads() {
    let installed = names(&["DejaVu Sans", "Nimbus Mono PS", "DejaVu Sans Mono"]);
    let font = terminal_font(&installed, || None);
    assert_eq!(font.family.as_ref(), "DejaVu Sans Mono");

    let font = terminal_font(&names(&["Nimbus Mono PS"]), || Some("Iosevka".into()));
    assert_eq!(font.family.as_ref(), "Nimbus Mono PS");

    let missing = terminal_font(&names(&["DejaVu Sans"]), || None);
    assert_eq!(missing.family.as_ref(), "JetBrainsMono NFM");
    assert!(missing.fallbacks.is_none());
}

#[test]
fn mono_text_takes_react_s_font_mono_stack_and_the_system_monospace_leads_on_macos_as_ui_monospace_does()
 {
    let mac = names(&["Menlo", "Monaco", "Courier New", "Helvetica", SYSTEM_MONO]);
    let font = mono_font(&mac, no_fontconfig);
    assert_eq!(font.family.as_ref(), SYSTEM_MONO);
    assert_eq!(fallbacks(&font), ["Menlo", "Monaco", "Courier New"]);
}

#[test]
fn without_the_system_monospace_menlo_leads_on_macos() {
    let mac = names(&[".SF NS Mono", "Menlo", "Monaco", "Courier New", "Helvetica"]);
    let font = mono_font(&mac, no_fontconfig);
    assert_eq!(font.family.as_ref(), "Menlo");
    assert_eq!(fallbacks(&font), ["Monaco", "Courier New"]);
}

#[test]
fn a_terminal_without_jetbrains_mono_takes_the_system_monospace_before_menlo() {
    let mac = names(&["Menlo", "Monaco", SYSTEM_MONO]);
    let font = terminal_font(&mac, no_fontconfig);
    assert_eq!(font.family.as_ref(), SYSTEM_MONO);
    assert_eq!(fallbacks(&font), ["Menlo", "Monaco"]);
}

#[test]
fn mono_text_on_linux_without_a_listed_family_takes_fontconfig_s_monospace() {
    let ubuntu = names(&["DejaVu Sans", "DejaVu Sans Mono"]);
    assert_eq!(
        mono_font(&ubuntu, || None).family.as_ref(),
        "DejaVu Sans Mono"
    );
    let fedora = names(&["Adwaita Sans", "Nimbus Mono PS", "Noto Sans Mono"]);
    assert_eq!(
        mono_font(&fedora, || Some("Nimbus Mono PS".into()))
            .family
            .as_ref(),
        "Nimbus Mono PS"
    );
}
