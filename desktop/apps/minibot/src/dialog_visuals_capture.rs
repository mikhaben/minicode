use std::borrow::Cow;
use std::path::PathBuf;

use gpui::WindowAppearance;
use minicode_launch::headless::Capture;
use minicode_theme::MiniMode;

use crate::dialog_stage::{Stage, stage};
use crate::mascot::MiniAssets;

const COUNTDOWN_FRAMES: u32 = 12;
const FONTS: [&[u8]; 2] = [
    include_bytes!("../assets/fonts/inter/inter-latin-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/inter/inter-latin-ext-opsz-normal.ttf"),
];

#[test]
#[ignore = "off-screen frames of every MiniBot settings dialog in Night and Day; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_minibot_dialogs_in_night_and_day() {
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    for (mode, name, appearance) in [
        (MiniMode::Night, "night", WindowAppearance::Dark),
        (MiniMode::Day, "day", WindowAppearance::Light),
    ] {
        for staged in Stage::ALL {
            let mut capture = Capture::new(MiniAssets);
            capture.app().update(|cx| {
                cx.text_system()
                    .add_fonts(FONTS.iter().map(|font| Cow::Borrowed(*font)).collect())
                    .expect("the bundled fonts");
                let tokens = minicode_theme::minibot_tokens(mode);
                cx.set_global(minicode_ui::FieldColors {
                    placeholder: tokens.ink3,
                    selection: tokens.accent,
                    caret: tokens.ink,
                });
                cx.set_global(tokens);
            });
            capture.open(appearance, move |window, cx| stage(staged, window, cx));
            if staged == Stage::PairDeviceCode {
                let mut frames = 0;
                capture
                    .until(staged.name(), move |_| {
                        frames += 1;
                        frames > COUNTDOWN_FRAMES
                    })
                    .expect("the ticking pairing code draws");
            } else {
                capture.settle(staged.name());
            }
            capture.save_png(&out.join(format!("{}-{name}.png", staged.name())));
        }
    }
}
