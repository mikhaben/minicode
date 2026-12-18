use gpui::TestAppContext;
use minicode_theme::MiniMode;

use crate::dialog_audit::assert_dialog_buttons;
use crate::dialog_stage::{Stage, stage};

fn open(stage_name: Stage, cx: &mut TestAppContext) -> &mut gpui::VisualTestContext {
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
    });
    let (_, cx) = cx.add_window_view(move |window, cx| stage(stage_name, window, cx));
    cx.simulate_resize(gpui::size(gpui::px(1100.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn every_button_of_every_dialog_comes_from_the_dialog_component(cx: &mut TestAppContext) {
    for staged in Stage::ALL {
        let mut app = cx.clone();
        let window = open(staged, &mut app);
        assert_dialog_buttons(window, staged.name());
    }
}
