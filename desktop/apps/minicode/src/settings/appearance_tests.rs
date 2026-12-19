use gpui::{AppContext, TestAppContext};

use super::AppearancePage;
use crate::settings::runtime::SettingsRuntime;

#[gpui::test]
fn reopening_the_custom_accent_starts_from_the_chosen_preset(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let page = cx.new(|cx| AppearancePage::new(runtime.store, cx));
    let preset = minicode_theme::ACCENT_PRESETS
        .iter()
        .filter_map(|preset| preset.color)
        .next_back()
        .expect("an accent preset with a colour");
    let rgb = u32::from(preset.r) << 16 | u32::from(preset.g) << 8 | u32::from(preset.b);
    page.update(cx, |page, cx| {
        page.toggle_custom(cx);
        page.toggle_custom(cx);
        page.prefs.accent = Some(format!("#{rgb:06x}"));
        page.commit(cx);
        page.toggle_custom(cx);
        assert_eq!(page.custom.read(cx).color(), rgb);
    });
}

#[gpui::test]
fn every_input_caret_takes_the_picked_accent(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let page = cx.new(|cx| AppearancePage::new(runtime.store, cx));
    for preset in minicode_theme::ACCENT_PRESETS
        .iter()
        .filter_map(|preset| preset.color)
    {
        page.update(cx, |page, cx| {
            page.prefs.accent = Some(format!("#{:02x}{:02x}{:02x}", preset.r, preset.g, preset.b));
            page.commit(cx);
        });
        cx.read(|cx| {
            let theme = minicode_ui::theme::theme(cx);
            assert_eq!(cx.global::<minicode_ui::FieldColors>().caret, theme.accent);
        });
    }
}

#[gpui::test]
fn restore_defaults_resets_every_appearance_row_and_its_managed_photo(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated appearance reset");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    std::fs::create_dir_all(&runtime.backgrounds).expect("photo directory");
    let photo = runtime.backgrounds.join("reset-photo.png");
    image::RgbaImage::new(2, 2)
        .save(&photo)
        .expect("managed photo");
    let page = cx.new(|cx| AppearancePage::new(runtime.store.clone(), cx));
    let picked = minicode_theme::ACCENT_PRESETS
        .iter()
        .filter_map(|preset| preset.color)
        .next_back()
        .expect("an accent preset with a colour");
    page.update(cx, |page, cx| {
        let prefs = &mut page.prefs;
        prefs.hue = 123;
        prefs.saturation = 31;
        prefs.lightness = 2;
        prefs.accent = Some(format!("#{:02x}{:02x}{:02x}", picked.r, picked.g, picked.b));
        prefs.transcript_layout = "full".into();
        prefs.transcript_anchor = false;
        prefs.show_changes_card = false;
        prefs.tasks_placement = super::TASKS_FLOATING.into();
        prefs.background_path = photo.to_string_lossy().into_owned();
        prefs.background_scope = "empty".into();
        prefs.background_effect = "dither".into();
        prefs.empty_opacity = 0.4;
        prefs.session_opacity = 0.5;
        prefs.sidebar_opacity = 0.6;
        prefs.blur = 9;
        prefs.body_glass = !super::Preferences::default().body_glass;
        prefs.ui_scale = 1.5;
        prefs.show_excluded_files = true;
        prefs.clock = "24h".into();
        prefs.orb_style = "rings".into();
        prefs.orb_palette = "full".into();
        prefs.orb_status_colors = "palette".into();
        prefs.vivid_status = true;
        prefs.sessions_in = super::SESSIONS_IN_EXPLORER.into();
        page.commit(cx);
        super::Local::write(&runtime.store, super::local::DIFF_VIEWER, "unified", cx)
            .expect("diff preference");
        page.restore_defaults(cx);
        let expected = super::Preferences {
            transcript_layout: "full".into(),
            transcript_anchor: false,
            show_changes_card: false,
            tasks_placement: super::TASKS_FLOATING.into(),
            ..Default::default()
        };
        assert_eq!(page.prefs, expected);
    });
    cx.run_until_parked();
    assert!(!photo.exists(), "reset removes its managed photo");
    assert_eq!(super::Local::load(&runtime.store).diff_viewer, "editor");
    assert_eq!(
        super::Preferences::load(&runtime.store.borrow()).expect("saved"),
        page.read_with(cx, |page, _| page.prefs.clone())
    );
}

#[gpui::test]
fn a_photo_preview_fills_its_card_and_remove_clears_the_image(cx: &mut TestAppContext) {
    use crate::settings::view::control_tests::click;
    let root = tempfile::tempdir().expect("synthetic photo root");
    let path = root.path().join("photo.png");
    image::RgbaImage::new(2, 2)
        .save(&path)
        .expect("synthetic image");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut page = AppearancePage::new(runtime.store, cx);
        page.prefs.background_path = path.to_string_lossy().into_owned();
        page
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(2400.)));
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    let preview = cx
        .debug_bounds("chat-background-preview")
        .expect("the full-card preview");
    assert!(preview.size.width > gpui::px(600.));
    assert_eq!(preview.size.height, gpui::px(144.));
    click(cx, "Remove");
    assert!(page.read_with(cx, |page, _| page.prefs.background_path.is_empty()));
}

#[gpui::test]
fn the_photo_button_disables_during_the_picker_and_reenables_after_cancel(cx: &mut TestAppContext) {
    use crate::settings::view::control_tests::click;
    let root = tempfile::tempdir().expect("isolated appearance preferences");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::locator::start_locating(cx);
    });
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AppearancePage::new(runtime.store, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(2400.)));
    cx.simulate_a11y_activation();
    click(cx, "Photo");
    assert!(cx.did_prompt_for_paths());
    assert!(
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("choose-background".into()),
            Some(minicode_ui::locator::Target::Press)
        )
        .is_none(),
        "a second import cannot start while picking"
    );
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert!(
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("choose-background".into()),
            Some(minicode_ui::locator::Target::Press)
        )
        .is_some()
    );
}

#[gpui::test]
fn the_orb_style_is_saved_normalised_installed_and_reset_by_restore_defaults(
    cx: &mut TestAppContext,
) {
    use minicode_ui::{OrbFamily, orb_family};
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    assert_eq!(cx.update(|cx| orb_family(cx)), OrbFamily::Matrix);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let page = cx.new(|cx| AppearancePage::new(runtime.store.clone(), cx));
    page.update(cx, |page, cx| {
        page.prefs.orb_style = "lattice".into();
        page.prefs.vivid_status = false;
        page.commit(cx);
    });
    assert_eq!(cx.update(|cx| orb_family(cx)), OrbFamily::Lattice);
    let stored: serde_json::Value = serde_json::from_str(
        runtime
            .store
            .borrow()
            .get(super::STORAGE_KEY)
            .expect("saved appearance"),
    )
    .expect("appearance json");
    assert_eq!(stored["orbStyle"], "lattice");
    assert_eq!(stored["vividStatus"], false);
    assert!(
        !super::Preferences::load(&runtime.store.borrow())
            .expect("reloaded appearance")
            .vivid_status
    );
    page.update(cx, |page, cx| {
        page.prefs.orb_style = "sparkles".into();
        page.commit(cx);
        assert_eq!(page.prefs.orb_style, "matrix");
        assert!(
            !page.prefs.vivid_status,
            "an invalid orb style preserves the tint preference"
        );
        page.prefs.orb_style = "rings".into();
        page.commit(cx);
        page.restore_defaults(cx);
        assert_eq!(page.prefs.orb_style, "matrix");
        assert!(page.prefs.vivid_status);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| orb_family(cx)), OrbFamily::Matrix);
    let saved = super::Preferences::load(&runtime.store.borrow()).expect("saved reset");
    assert_eq!(saved.orb_style, "matrix");
    assert!(saved.vivid_status);
}

#[gpui::test]
fn the_display_group_offers_dots_rings_and_lattice(cx: &mut TestAppContext) {
    use crate::settings::view::control_tests::click;
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::locator::start_locating(cx);
    });
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AppearancePage::new(runtime.store, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(2400.)));
    cx.simulate_a11y_activation();
    click(cx, "Rings");
    assert_eq!(
        page.read_with(cx, |page, _| page.prefs.orb_style.clone()),
        "rings"
    );
    assert_eq!(
        cx.update(|_, cx| minicode_ui::orb_family(cx)),
        minicode_ui::OrbFamily::Rings
    );
}

#[gpui::test]
fn a_saved_colored_status_orbs_key_leaves_vivid_status_at_its_default(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    runtime
        .store
        .borrow_mut()
        .set(
            super::STORAGE_KEY,
            r#"{"coloredStatusOrbs":false,"orbStyle":"rings"}"#,
        )
        .expect("an older appearance file");
    let loaded = super::Preferences::load(&runtime.store.borrow()).expect("it still loads");
    assert!(loaded.vivid_status);
    assert_eq!(loaded.orb_style, "rings");
}

#[gpui::test]
fn the_chat_page_switches_tasks_and_sticky_notes_between_docked_and_floating(
    cx: &mut TestAppContext,
) {
    use super::{TasksPlacement, tasks_placement};
    use crate::settings::view::control_tests::click;
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::locator::start_locating(cx);
    });
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let store = runtime.store.clone();
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut page = AppearancePage::new(store, cx);
        page.chat = true;
        page
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(1600.)));
    cx.simulate_a11y_activation();
    assert_eq!(
        cx.update(|_, cx| tasks_placement(cx)),
        TasksPlacement::Docked,
        "a fresh install docks tasks and sticky notes"
    );
    click(cx, "Floating");
    assert_eq!(
        page.read_with(cx, |page, _| page.prefs.tasks_placement.clone()),
        super::TASKS_FLOATING
    );
    assert_eq!(
        cx.update(|_, cx| tasks_placement(cx)),
        TasksPlacement::Floating
    );
    assert_eq!(
        super::Preferences::load(&runtime.store.borrow())
            .expect("saved")
            .tasks_placement,
        super::TASKS_FLOATING
    );
    click(cx, "Docked");
    assert_eq!(
        cx.update(|_, cx| tasks_placement(cx)),
        TasksPlacement::Docked
    );
}

#[gpui::test]
fn orb_palette_and_status_colors_save_normalise_apply_and_reset_independently(
    cx: &mut TestAppContext,
) {
    use crate::settings::view::control_tests::click;
    use minicode_ui::{OrbPaletteMode, OrbStatusColors, orb_palette};
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::locator::start_locating(cx);
    });
    assert_eq!(cx.update(|cx| orb_palette(cx).mode), OrbPaletteMode::Full);
    assert_eq!(
        cx.update(|cx| orb_palette(cx).status),
        OrbStatusColors::Special
    );
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let store = runtime.store.clone();
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AppearancePage::new(store, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(2400.)));
    cx.simulate_a11y_activation();
    click(cx, "Monochrome");
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).mode),
        OrbPaletteMode::Monochrome
    );
    click(cx, "Full color");
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).mode),
        OrbPaletteMode::Full
    );
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).status),
        OrbStatusColors::Special
    );
    click(cx, "Use status colors");
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).mode),
        OrbPaletteMode::Full
    );
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).status),
        OrbStatusColors::Palette
    );
    click(cx, "Tinted");
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).mode),
        OrbPaletteMode::Tinted
    );
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).status),
        OrbStatusColors::Palette
    );
    let default_colors = cx.update(|_, cx| orb_palette(cx).colors);
    assert_eq!(default_colors, minicode_ui::OrbColors::DEFAULT);
    let picked = minicode_theme::ACCENT_PRESETS
        .iter()
        .filter_map(|preset| preset.color)
        .next_back()
        .expect("an accent preset with a colour");
    let accent_hex = format!("#{:02x}{:02x}{:02x}", picked.r, picked.g, picked.b);
    page.update(cx, |page, cx| {
        page.prefs.accent = Some(accent_hex.clone());
        page.commit(cx);
    });
    cx.run_until_parked();
    let accent_colors = cx.update(|_, cx| orb_palette(cx).colors);
    assert_ne!(accent_colors.main, default_colors.main);
    assert_ne!(accent_colors.complementary, default_colors.complementary);
    assert_ne!(accent_colors.tertiary, default_colors.tertiary);
    page.update(cx, |page, cx| {
        page.prefs.vivid_status = true;
        page.commit(cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| orb_palette(cx).colors), accent_colors);
    let saved = super::Preferences::load(&runtime.store.borrow()).expect("saved palette");
    assert_eq!(saved.orb_palette, "tinted");
    assert_eq!(saved.orb_status_colors, "palette");
    assert_eq!(saved.accent.as_deref(), Some(accent_hex.as_str()));
    page.update(cx, |page, cx| {
        page.prefs.orb_palette = "neon".into();
        page.prefs.orb_status_colors = "rainbow".into();
        page.commit(cx);
        assert_eq!(page.prefs.orb_palette, "full");
        assert_eq!(page.prefs.orb_status_colors, "special");
        page.prefs.orb_palette = "tinted".into();
        page.prefs.orb_status_colors = "palette".into();
        page.commit(cx);
        page.restore_defaults(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).mode),
        OrbPaletteMode::Full
    );
    assert_eq!(
        cx.update(|_, cx| orb_palette(cx).status),
        OrbStatusColors::Special
    );
}

#[gpui::test]
fn a_first_run_starts_with_the_look_the_owner_chose(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated appearance settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let first = super::Preferences::load(&runtime.store.borrow()).expect("a first run");
    let chosen = super::Preferences {
        hue: 240,
        saturation: 70,
        lightness: 4,
        accent: None,
        sidebar_opacity: 0.9,
        blur: 30,
        ui_scale: 1.,
        sessions_in: "rail".into(),
        show_excluded_files: false,
        clock: "system".into(),
        orb_style: "matrix".into(),
        orb_palette: "full".into(),
        orb_status_colors: "special".into(),
        vivid_status: true,
        ..first.clone()
    };
    assert_eq!(first, chosen);
    let local = super::Local::load(&runtime.store);
    assert_eq!(local.diff_viewer, "editor");
    assert!(local.sounds && local.notes && local.quick_composer);
}

#[test]
fn an_unknown_or_missing_tasks_placement_loads_docked() {
    for saved in [r#"{}"#, r#"{"tasksPlacement":"sidebar"}"#] {
        let loaded: super::Preferences = serde_json::from_str(saved).expect("appearance file");
        assert_eq!(
            loaded.normalized().tasks_placement,
            super::TASKS_DOCKED,
            "{saved}"
        );
    }
}
