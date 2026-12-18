use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, black, div, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::field::{self, Field, FieldColors, FieldKind};
use minicode_ui::locator::{self, Find, Located, Target};
use minicode_ui::{Button, HugeIcon, IconButton};

struct Host {
    field: Entity<Field>,
    clicks: Rc<Cell<u32>>,
}

struct DeferredProbe;

impl Render for DeferredProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .w(px(120.))
            .h(px(40.))
            .child(locator::probe(
                Target::Surface,
                Some("deferred".into()),
                "Deferred".into(),
            ))
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        locator::begin_frame(cx);
        let clicks = self.clicks.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w(px(400.))
            .text_size(px(14.))
            .line_height(px(22.))
            .child(
                div().debug_selector(|| "send".into()).child(
                    Button::primary("send", "Send now")
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                ),
            )
            .child(IconButton::new("close", HugeIcon::X, px(14.), "Close"))
            .child(
                div()
                    .h(px(0.))
                    .overflow_hidden()
                    .child(Button::ghost("hidden", "Hidden")),
            )
            .child(
                div()
                    .debug_selector(|| "field".into())
                    .child(self.field.clone()),
            )
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<Host>, Rc<Cell<u32>>, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: black().opacity(0.4),
            selection: black().opacity(0.3),
            caret: black(),
        });
    });
    let clicks = Rc::new(Cell::new(0));
    let host_clicks = clicks.clone();
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Message Mini");
            field
        });
        Host {
            field,
            clicks: host_clicks,
        }
    });
    cx.run_until_parked();
    (host, clicks, cx)
}

fn locate(cx: &mut VisualTestContext) -> Vec<Located> {
    cx.update(|window, cx| {
        locator::start_locating(cx);
        window.refresh();
    });
    cx.run_until_parked();
    cx.update(|_, cx| locator::located(cx).to_vec())
}

fn field_text(host: &Entity<Host>, cx: &mut VisualTestContext) -> String {
    host.update(cx, |host, cx| host.field.read(cx).text().to_owned())
}

#[gpui::test]
fn nothing_is_located_until_a_replay_starts_locating(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx);
    cx.update(|_, cx| {
        assert!(!locator::locating(cx));
        assert!(locator::located(cx).is_empty());
    });
}

#[gpui::test]
fn a_probe_without_an_app_argument_registers_only_while_replay_is_active(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| DeferredProbe);
    cx.run_until_parked();
    assert!(cx.read(|cx| locator::located(cx).is_empty()));
    let located = locate(cx);
    assert_eq!(located.len(), 1);
    assert_eq!(located[0].id.as_deref(), Some("deferred"));
    assert_eq!(located[0].bounds.size, gpui::size(px(120.), px(40.)));
}

#[gpui::test]
fn the_kit_registers_its_buttons_and_fields_with_their_ids_labels_and_visible_bounds(
    cx: &mut TestAppContext,
) {
    let (_, _, cx) = open(cx);
    let located = locate(cx);
    let names: Vec<_> = located
        .iter()
        .map(|item| {
            (
                item.target,
                item.id.as_deref().map(str::to_owned),
                item.label.to_string(),
            )
        })
        .collect();
    assert_eq!(
        names,
        vec![
            (Target::Press, Some("send".into()), "Send now".into()),
            (Target::Press, Some("close".into()), "Close".into()),
            (Target::Field, None, "Message Mini".into()),
        ]
    );
    let send = cx.debug_bounds("send").expect("send bounds");
    assert_eq!(located[0].bounds, send);
    assert!(cx.update(|_, cx| locator::frames(cx)) > 0);
}

#[gpui::test]
fn find_matches_an_id_or_a_label_prefix_within_a_target(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx);
    let located = locate(cx);
    let label = |prefix: &str| Find::Label(prefix.into());
    assert_eq!(
        locator::find(&located, &label("Send"), Some(Target::Press))
            .map(|item| item.label.to_string()),
        Some("Send now".into())
    );
    assert_eq!(
        locator::find(&located, &Find::Id("close".into()), None).map(|item| item.label.to_string()),
        Some("Close".into())
    );
    assert!(locator::find(&located, &label("Message"), Some(Target::Press)).is_none());
    assert!(locator::find(&located, &label("Message"), Some(Target::Field)).is_some());
    assert!(locator::find(&located, &label("Hidden"), None).is_none());
    assert!(locator::find(&located, &label("now"), None).is_none());
}

#[gpui::test]
fn disabled_fields_are_visible_but_cannot_be_clicked_or_typed_by_replay(cx: &mut TestAppContext) {
    let (host, _, cx) = open(cx);
    host.update(cx, |host, cx| {
        host.field
            .update(cx, |field, cx| field.set_disabled(true, cx))
    });
    let located = locate(cx);
    let find = Find::Label("Message Mini".into());
    assert!(locator::find(&located, &find, Some(Target::Field)).is_none());
    assert!(locator::find(&located, &find, Some(Target::Surface)).is_some());
    host.update(cx, |host, cx| {
        host.field
            .update(cx, |field, cx| field.set_disabled(false, cx))
    });
    assert!(locator::find(&locate(cx), &find, Some(Target::Field)).is_some());
}

#[gpui::test]
fn a_press_at_a_located_button_runs_its_click_handler(cx: &mut TestAppContext) {
    let (_, clicks, cx) = open(cx);
    let located = locate(cx);
    let send = locator::find(&located, &Find::Id("send".into()), None)
        .expect("send")
        .clone();
    cx.update(|window, cx| locator::press(&send, window, cx));
    cx.run_until_parked();
    assert_eq!(clicks.get(), 1);
}

#[gpui::test]
fn pressing_a_field_focuses_it_and_typed_text_lands_in_it(cx: &mut TestAppContext) {
    let (host, _, cx) = open(cx);
    let located = locate(cx);
    let refused = cx.update(|window, cx| locator::type_text("x", window, cx));
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.contains("reached no text input")),
        "{refused:?}"
    );
    let field = locator::find(
        &located,
        &Find::Label("Message".into()),
        Some(Target::Field),
    )
    .expect("field")
    .clone();
    cx.update(|window, cx| locator::press(&field, window, cx));
    cx.run_until_parked();
    let typed =
        cx.update(|window, cx| locator::type_text("Check the Sidebar, then report.", window, cx));
    assert_eq!(typed, Ok(()));
    cx.run_until_parked();
    assert_eq!(field_text(&host, cx), "Check the Sidebar, then report.");
}

#[gpui::test]
fn stopping_removes_the_registry_and_the_markers(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx);
    assert_eq!(locate(cx).len(), 3);
    cx.update(|window, cx| {
        locator::stop_locating(cx);
        window.refresh();
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(!locator::locating(cx));
        assert!(locator::located(cx).is_empty());
    });
}

#[test]
fn ambiguous_archive_labels_name_the_locator_and_each_match() {
    let rows: Vec<_> = [
        ("archive-row", "Archive Review"),
        ("archive-menu", "Archive"),
    ]
    .into_iter()
    .map(|(id, label)| Located {
        target: Target::Press,
        id: Some(id.into()),
        label: label.into(),
        bounds: Default::default(),
    })
    .collect();
    let error = std::panic::catch_unwind(|| {
        locator::find(&rows, &Find::Label("Archive".into()), Some(Target::Press))
    })
    .expect_err("Archive must not silently select the row instead of the menu");
    let message = *error.downcast::<String>().expect("an ambiguity diagnostic");
    for detail in [
        "Archive",
        "2",
        "archive-row",
        "archive-menu",
        "Archive Review",
    ] {
        assert!(message.contains(detail), "{message}");
    }
}

#[test]
fn duplicate_ids_name_the_locator_and_each_match() {
    let rows: Vec<_> = ["First action", "Second action"]
        .into_iter()
        .map(|label| Located {
            target: Target::Press,
            id: Some("same-id".into()),
            label: label.into(),
            bounds: Default::default(),
        })
        .collect();
    let error =
        std::panic::catch_unwind(|| locator::find(&rows, &Find::Id("same-id".into()), None))
            .expect_err("a duplicate id must not silently select the first action");
    let message = *error.downcast::<String>().expect("an ambiguity diagnostic");
    for detail in ["same-id", "2", "First action", "Second action"] {
        assert!(message.contains(detail), "{message}");
    }
}

struct DuplicateSelectors;

impl Render for DuplicateSelectors {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().children((0..2).map(|_| {
            div()
                .debug_selector(|| "shared-selector".into())
                .w(px(20.))
                .h(px(20.))
        }))
    }
}

#[gpui::test]
fn duplicate_debug_selectors_name_the_selector_and_both_bounds(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| DuplicateSelectors);
    cx.run_until_parked();
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cx.debug_bounds("shared-selector")
    }))
    .expect_err("a selector shared by two elements must not choose one");
    let message = *error.downcast::<String>().expect("an ambiguity diagnostic");
    for detail in ["shared-selector", "2", "0px", "20px"] {
        assert!(message.contains(detail), "{message}");
    }
}
