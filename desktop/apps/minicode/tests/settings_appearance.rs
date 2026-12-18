use gpui::{AppContext, Context, IntoElement, Render, TestAppContext, Window, div};
use minicode_native::settings::appearance::Preferences;
use minicode_native::settings::background_pixels::{
    Effect, background_texture, import_image, read_image, render_background_scaled,
};
use minicode_theme::{Theme, derive_theme};

#[test]
fn unknown_stored_choices_use_the_react_defaults() {
    let prefs = Preferences {
        transcript_layout: "unknown".into(),
        background_scope: "unknown".into(),
        background_effect: "unknown".into(),
        clock: "unknown".into(),
        accent: Some("not-a-color".into()),
        ..Preferences::default()
    }
    .normalized();
    assert_eq!(prefs.transcript_layout, "chat");
    assert_eq!(prefs.background_scope, "all");
    assert_eq!(prefs.background_effect, "none");
    assert_eq!(prefs.clock, "system");
    assert_eq!(prefs.accent, None);
}

#[gpui::test]
fn restoring_appearance_preserves_the_chat_review_card_choice(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated chat settings");
    cx.update(|cx| minicode_native::settings::runtime::init(root.path(), cx));
    let store = std::rc::Rc::new(std::cell::RefCell::new(
        minicode_native::device::DeviceSettings::load(root.path()),
    ));
    let (page, cx) = cx.add_window_view(|_, cx| {
        let mut page =
            minicode_native::settings::appearance::AppearancePage::new(store.clone(), cx);
        page.chat = true;
        page
    });
    cx.run_until_parked();
    let toggle = cx
        .debug_bounds("changes-card")
        .expect("Changed files card in Chat settings");
    cx.simulate_click(toggle.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(!page.read_with(cx, |page, _| page.prefs.show_changes_card));
    assert!(!cx.read(|cx| cx.global::<Preferences>().show_changes_card));
    page.update(cx, |page, cx| page.restore_defaults(cx));
    assert!(
        !Preferences::load(&minicode_native::device::DeviceSettings::load(root.path()))
            .expect("saved chat preference")
            .show_changes_card
    );
}

struct ThemeProbe {
    theme: Option<Theme>,
}

impl Render for ThemeProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = Some(*cx.global::<Theme>());
        div()
    }
}

#[gpui::test]
fn changing_the_accent_and_scale_updates_both_open_windows(cx: &mut TestAppContext) {
    cx.update(|cx| Preferences::default().apply(cx));
    let first = cx.add_window(|_, _| ThemeProbe { theme: None });
    let second = cx.add_window(|_, _| ThemeProbe { theme: None });
    let accent = minicode_theme::ACCENT_PRESETS[1]
        .color
        .expect("blue preset");
    let prefs = Preferences {
        accent: Some(format!("#{:02x}{:02x}{:02x}", accent.r, accent.g, accent.b)),
        ui_scale: 1.7,
        ..Preferences::default()
    };
    let expected = derive_theme(&prefs.tint());
    cx.update(|cx| prefs.apply(cx));
    cx.run_until_parked();
    for window in [first, second] {
        window
            .update(cx, |probe, window, _| {
                assert_eq!(probe.theme, Some(expected));
                assert_eq!(window.content_zoom(), 1.7);
            })
            .expect("window remains open");
    }
}

#[gpui::test]
fn window_initialization_keeps_the_devices_saved_tint(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated window preferences");
    let prefs = Preferences {
        hue: 100,
        saturation: 50,
        ..Preferences::default()
    };
    let expected = derive_theme(&prefs.tint());
    cx.update(|cx| prefs.apply(cx));
    let _workspace = cx.new(|cx| {
        minicode_native::workspace::Workspace::new(
            None,
            minicode_native::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    assert_eq!(cx.read(|cx| *cx.global::<Theme>()), expected);
}

#[test]
fn dither_samples_two_pixel_cells_before_applying_the_bayer_threshold() {
    let source = image::RgbaImage::from_pixel(4, 2, image::Rgba([128, 64, 32, 77]));
    let output = background_texture(source, Effect::Dither);
    assert_eq!(output.get_pixel(0, 0).0, [255, 128, 64, 77]);
    assert_eq!(output.get_pixel(1, 1).0, [255, 128, 64, 77]);
    assert_eq!(output.get_pixel(2, 0).0, [10, 5, 3, 77]);
}

#[test]
fn scanlines_preserve_alpha_and_only_darken_every_third_row() {
    let source = image::RgbaImage::from_pixel(1, 4, image::Rgba([100, 200, 50, 77]));
    let output = background_texture(source, Effect::Scanlines);
    assert_eq!(output.get_pixel(0, 0).0, [52, 104, 26, 77]);
    assert_eq!(output.get_pixel(0, 1).0, [100, 200, 50, 77]);
    assert_eq!(output.get_pixel(0, 3).0, [52, 104, 26, 77]);
}

#[test]
fn plain_preview_has_no_fade_but_haze_fades_into_the_background() {
    let source = image::RgbaImage::from_pixel(4, 12, image::Rgba([100, 150, 200, 255]));
    let plain = render_background_scaled(&source, Effect::None, (4, 12), true, true, 1., [0; 3]);
    assert_eq!(plain, source);
    let haze = render_background_scaled(
        &source,
        Effect::GradientBlur,
        (4, 12),
        true,
        true,
        1.,
        [0; 3],
    );
    assert_eq!(haze.get_pixel(0, 0)[3], 255);
    assert_eq!(haze.get_pixel(0, 11)[3], 0);
}

#[test]
fn a_large_background_keeps_the_viewports_aspect_ratio_in_its_bounded_texture() {
    let source = image::RgbaImage::from_pixel(4, 2, image::Rgba([100, 150, 200, 255]));
    let output =
        render_background_scaled(&source, Effect::None, (4096, 2048), true, true, 1., [0; 3]);
    assert_eq!(output.dimensions(), (2048, 1024));
}

#[test]
fn haze_blends_into_the_current_theme_with_reacts_piecewise_overlay() {
    let source = image::RgbaImage::from_pixel(2, 100, image::Rgba([255, 255, 255, 255]));
    let background = [100, 150, 200];
    let output = render_background_scaled(
        &source,
        Effect::GradientBlur,
        (2, 100),
        true,
        true,
        1.,
        background,
    );
    for (y, opacity) in [(38, 0.26), (55, 0.55), (76, 0.78)] {
        let actual = output.get_pixel(0, y);
        for c in 0..3 {
            let expected = (255. * (1. - opacity) + background[c] as f32 * opacity).round() as u8;
            assert_eq!(actual[c], expected, "row {y}, channel {c}");
        }
    }
}

#[test]
fn an_imported_background_survives_deleting_the_selected_source() {
    let root = tempfile::tempdir().expect("isolated images");
    let source = root.path().join("source.png");
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([100, 150, 200, 255]));
    image.save(&source).expect("source image");
    let imported = import_image(&source, &root.path().join("backgrounds")).expect("managed image");
    std::fs::remove_file(source).expect("remove synthetic source");
    assert_eq!(
        read_image(std::path::Path::new(&imported)).expect("managed image remains"),
        image
    );
}

#[test]
fn background_cleanup_removes_only_the_managed_copy() {
    let root = tempfile::tempdir().expect("isolated images");
    let directory = root.path().join("backgrounds");
    std::fs::create_dir(&directory).expect("managed directory");
    let original = root.path().join("original.png");
    let managed = directory.join("copy.png");
    std::fs::write(&original, b"source").expect("source");
    std::fs::write(&managed, b"copy").expect("managed copy");
    minicode_native::settings::background_pixels::remove_managed_image(
        original.to_str().expect("path"),
        &directory,
    )
    .expect("ignore unowned source");
    minicode_native::settings::background_pixels::remove_managed_image(
        managed.to_str().expect("path"),
        &directory,
    )
    .expect("remove managed copy");
    assert!(original.exists());
    assert!(!managed.exists());
}
