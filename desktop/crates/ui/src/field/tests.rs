use gpui::{TextRun, blue, red, white};

use super::element::styled_runs;
use super::*;

fn base(len: usize) -> TextRun {
    TextRun {
        len,
        font: gpui::font("Inter"),
        color: white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn shape(runs: &[TextRun]) -> Vec<(usize, Hsla, bool)> {
    runs.iter()
        .map(|run| (run.len, run.color, run.underline.is_some()))
        .collect()
}

#[test]
fn highlights_colour_their_utf16_ranges_and_marked_text_is_underlined() {
    let mut text = FieldText::new("😀 /plan @a.rs".into(), Selection::caret(0));
    let highlights = [
        Highlight {
            range: 3..8,
            color: red(),
        },
        Highlight {
            range: 9..14,
            color: blue(),
        },
    ];
    let runs = styled_runs(&text, &highlights, base(text.text().len()));
    assert_eq!(
        shape(&runs),
        vec![
            (5, white(), false),
            (5, red(), false),
            (1, white(), false),
            (5, blue(), false)
        ]
    );
    text.set_selection(Selection::caret(14));
    text.replace_and_mark_text_in_range(None, "x", None);
    let runs = styled_runs(&text, &highlights, base(text.text().len()));
    assert_eq!(
        runs.last().map(|run| (run.len, run.underline.is_some())),
        Some((1, true))
    );
}

#[test]
fn a_stale_highlight_past_the_end_is_clamped() {
    let text = FieldText::new("ab".into(), Selection::caret(0));
    let runs = styled_runs(
        &text,
        &[Highlight {
            range: 1..40,
            color: red(),
        }],
        base(2),
    );
    assert_eq!(shape(&runs), vec![(1, white(), false), (1, red(), false)]);
}

#[gpui::test]
fn unfocused_placeholder_shows_only_when_empty_enabled_and_unfocused_without_changing_label(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{
        AppContext, Entity, Focusable, IntoElement, ParentElement, Render, div, prelude::*,
    };

    struct Host {
        field: Entity<Field>,
        other: FocusHandle,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().track_focus(&self.other).child(self.field.clone())
        }
    }

    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(FieldColors::minicode(&theme));
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Composer");
            field.set_placeholder("Original placeholder", cx);
            field.set_unfocused_placeholder(Some("⌘L to focus chat".into()), cx);
            field
        });
        Host {
            field,
            other: cx.focus_handle(),
        }
    });
    let (field, other) = host.read_with(cx, |host, _| (host.field.clone(), host.other.clone()));
    cx.update(|window, cx| window.focus(&other, cx));
    cx.run_until_parked();

    assert_eq!(
        cx.update(|window, cx| field.read(cx).displayed_placeholder(window).to_owned()),
        "⌘L to focus chat"
    );
    assert_eq!(
        field.read_with(cx, |field, _| field.label.to_string()),
        "Composer"
    );

    let handle = field.read_with(cx, |field, cx| field.focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|window, cx| field.read(cx).displayed_placeholder(window).to_owned()),
        "Original placeholder"
    );

    cx.update(|window, cx| window.focus(&other, cx));
    field.update(cx, |field, cx| field.set_disabled(true, cx));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|window, cx| field.read(cx).displayed_placeholder(window).to_owned()),
        "Original placeholder"
    );

    field.update(cx, |field, cx| {
        field.set_disabled(false, cx);
        field.set_unfocused_placeholder(None, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|window, cx| field.read(cx).displayed_placeholder(window).to_owned()),
        "Original placeholder"
    );
}
