use gpui::{
    AppContext, Bounds, ClipboardItem, Context, Entity, Focusable, IntoElement, Modifiers,
    ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, black, div, point,
    px, size,
};
use minicode_app_client::rules::pairing_qr::qr_path;
use minicode_protocol::auth::PairingQr;
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::field::{self, Field, FieldColors};
use minicode_ui::input::{InputLook, RevealLook, TextInput, secret_field};
use minicode_ui::qr::{QrCode, QrLook, module_bounds};
use minicode_ui::step_dialog::step_meta;
use minicode_ui::usage_meter::{MeterLook, MeterTone, UsageMeter};

fn qr_21() -> PairingQr {
    PairingQr {
        size: 21,
        modules: (0..21 * 21)
            .map(|index| {
                if (index * 7 + index / 21 * 3) % 5 < 2 {
                    '1'
                } else {
                    '0'
                }
            })
            .collect(),
    }
}

struct Secret {
    field: Entity<Field>,
}

impl Render for Secret {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tokens = minibot_tokens(MiniMode::Night);
        div().w(px(400.)).text_size(px(14.)).child(
            TextInput::new("token", self.field.clone(), InputLook::minibot(&tokens))
                .secure("setup token", RevealLook::minibot(&tokens)),
        )
    }
}

fn secret(cx: &mut TestAppContext) -> (Entity<Field>, &mut VisualTestContext) {
    cx.update(|cx| {
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: black().opacity(0.4),
            selection: black().opacity(0.3),
            caret: black(),
        });
    });
    let (host, cx) = cx.add_window_view(|_, cx| Secret {
        field: cx.new(secret_field),
    });
    let field = host.update(cx, |host, _| host.field.clone());
    field.update_in(cx, |field, window, cx| {
        window.focus(&field.focus_handle(cx), cx);
        field.set_text("sk-secret", cx);
    });
    cx.run_until_parked();
    (field, cx)
}

fn copied(cx: &mut VisualTestContext) -> Option<String> {
    cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    cx.simulate_keystrokes("cmd-a cmd-c");
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .filter(|text| text != "before")
}

mod ui {
    mod pairing_kit {
        use super::super::*;

        #[test]
        fn a_21_by_21_qr_paints_exactly_its_dark_modules_offset_by_the_quiet_zone() {
            let qr = qr_21();
            let code = QrCode::new(&qr, QrLook::minicode(&derive_theme(&DEFAULT_APPEARANCE)));
            let painted = code.painted().expect("a whole QR paints");
            assert_eq!(painted.side, 29);
            let dark: Vec<(u32, u32)> = qr
                .modules
                .char_indices()
                .filter(|(_, module)| *module == '1')
                .map(|(index, _)| (index as u32 % 21 + 4, index as u32 / 21 + 4))
                .collect();
            let rects: Vec<(u32, u32)> = painted.dark.iter().map(|rect| (rect.x, rect.y)).collect();
            assert_eq!(rects, dark);
            let area = Bounds::new(point(px(10.), px(20.)), size(px(290.), px(290.)));
            let first = module_bounds(painted, area)[0];
            assert_eq!(
                first.origin,
                point(
                    px(10. + 10. * rects[0].0 as f32),
                    px(20. + 10. * rects[0].1 as f32)
                )
            );
            assert_eq!(first.size, size(px(10.), px(10.)));
        }

        #[test]
        fn a_qr_whose_modules_do_not_fill_its_square_paints_nothing() {
            let mut qr = qr_21();
            qr.modules.pop();
            assert!(qr_path(&qr).is_none());
            let code = QrCode::new(&qr, QrLook::minibot(&minibot_tokens(MiniMode::Day)));
            assert!(code.painted().is_none());
        }

        #[gpui::test]
        fn a_masked_secret_copies_nothing_until_it_is_revealed(cx: &mut TestAppContext) {
            let (field, cx) = secret(cx);
            assert_eq!(copied(cx), None);
            cx.simulate_keystrokes("cmd-x");
            assert_eq!(
                field.read_with(cx, |field, _| field.text().to_owned()),
                "sk-secret"
            );
            let reveal = cx
                .debug_bounds("token-reveal")
                .expect("reveal button")
                .center();
            cx.simulate_click(reveal, Modifiers::none());
            cx.run_until_parked();
            field.update_in(cx, |field, window, cx| {
                window.focus(&field.focus_handle(cx), cx)
            });
            assert_eq!(copied(cx).as_deref(), Some("sk-secret"));
        }

        #[test]
        fn the_step_line_names_the_place_and_the_step() {
            let steps = vec!["Agent".into(), "Name".into(), "Look".into()];
            assert_eq!(step_meta(&steps, 1), "2 of 3 · Name");
            assert_eq!(step_meta(&steps, 3), "");
        }

        #[test]
        fn a_meter_clamps_its_fraction() {
            let look = MeterLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
            assert_eq!(UsageMeter::bar(1.4, MeterTone::Hot, look).fraction(), 1.);
            assert_eq!(
                UsageMeter::ring(f32::NAN, MeterTone::Normal, look).fraction(),
                0.
            );
            assert_eq!(UsageMeter::ring(-0.2, MeterTone::Warm, look).fraction(), 0.);
        }
    }
}
