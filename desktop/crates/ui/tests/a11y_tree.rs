use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, TestAppContext, VisualTestContext, Window, black, div,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::a11y::{Control, Tree};
use minicode_ui::button::Button;
use minicode_ui::field::{self, Field, FieldColors, FieldKind};

struct Three(FocusHandle, Entity<Field>);

impl Focusable for Three {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.0.clone()
    }
}

impl Render for Three {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.0)
            .on_key_down(minicode_ui::focus::traverse)
            .child(Button::primary("first", "First"))
            .child(Button::ghost("second", "Second"))
            .child(self.1.clone())
            .child(
                div()
                    .on_key_down(|event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "tab" {
                            cx.stop_propagation();
                        }
                    })
                    .child(Button::ghost("keeps-tab", "Keeps Tab")),
            )
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<Three>, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: black(),
            selection: black(),
            caret: black(),
        });
    });
    let (view, cx) = cx.add_window_view(|_, cx| {
        let note = cx.new(|cx| {
            let mut note = Field::new(FieldKind::MultiLine, cx);
            note.set_label("Note");
            note
        });
        Three(cx.focus_handle(), note)
    });
    cx.update(|window, cx| {
        let root = view.read(cx).0.clone();
        root.focus(window, cx);
    });
    cx.run_until_parked();
    (view, cx)
}

fn tree(cx: &mut VisualTestContext) -> Tree {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .expect("a tree once a reader connects")
}

fn focused(cx: &mut VisualTestContext) -> Option<String> {
    tree(cx).focused().map(|control| control.name)
}

fn note(view: &Entity<Three>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |three, cx| three.1.read(cx).text().to_owned())
}

#[gpui::test]
fn a_connected_screen_reader_sees_each_control_by_its_role_and_name(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    assert!(cx.update(|window, _| Tree::read(window)).is_none());
    cx.simulate_a11y_activation();
    assert_eq!(
        tree(cx).controls(),
        [
            Control::new("Button", "First"),
            Control::new("Button", "Keeps Tab"),
            Control::new("Button", "Second"),
            Control::new("MultilineTextInput", "Note"),
        ]
    );
}

struct ClippedControls;

impl Render for ClippedControls {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gpui::{Styled, px};
        div().w(px(200.)).h(px(100.)).overflow_hidden().child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(100.))
                .child(Button::primary("visible", "Visible"))
                .child(Button::primary("clipped", "Clipped")),
        )
    }
}

#[gpui::test]
fn screen_reader_diagnostics_measure_bounds_and_ancestor_clipping(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (_, cx) = cx.add_window_view(|_, _| ClippedControls);
    cx.simulate_a11y_activation();
    let measurements = tree(cx).measurements();
    let visible = measurements
        .iter()
        .find(|row| row.control.name == "Visible")
        .expect("visible button geometry");
    let clipped = measurements
        .iter()
        .find(|row| row.control.name == "Clipped")
        .expect("clipped button geometry");
    assert_eq!(visible.bounds, [0., 0., 200., 28.]);
    assert_eq!(clipped.bounds, [0., 128., 200., 28.]);
    assert_eq!(clipped.clip, [0., 0., 200., 100.]);
    assert!(visible.visible());
    assert!(!clipped.visible());
    assert!(
        tree(cx)
            .controls()
            .contains(&Control::new("Button", "Clipped")),
        "measurement does not hide a control from the reader tree"
    );
}

#[gpui::test]
fn tab_and_shift_tab_walk_the_tab_stops_in_order(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    cx.simulate_a11y_activation();
    assert_eq!(focused(cx), None);
    cx.simulate_keystrokes("tab");
    assert_eq!(focused(cx).as_deref(), Some("First"));
    cx.simulate_keystrokes("tab");
    assert_eq!(focused(cx).as_deref(), Some("Second"));
    cx.simulate_keystrokes("tab");
    assert_eq!(focused(cx).as_deref(), Some("Note"));
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(cx).as_deref(), Some("Second"));
    cx.simulate_keystrokes("cmd-tab");
    assert_eq!(focused(cx).as_deref(), Some("Second"));
    assert_eq!(
        note(&view, cx),
        "",
        "Tab leaves a text field instead of typing into it"
    );
}

#[gpui::test]
fn a_disabled_field_is_no_tab_stop(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    cx.simulate_a11y_activation();
    view.update(cx, |three, cx| {
        three.1.update(cx, |note, cx| note.set_disabled(true, cx))
    });
    cx.simulate_keystrokes("tab tab tab");
    assert_eq!(focused(cx).as_deref(), Some("Keeps Tab"));
}

#[gpui::test]
fn a_control_that_takes_tab_keeps_it(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    cx.simulate_a11y_activation();
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(cx).as_deref(), Some("Keeps Tab"));
    cx.simulate_keystrokes("tab");
    assert_eq!(focused(cx).as_deref(), Some("Keeps Tab"));
}

struct Trapped {
    root: FocusHandle,
    dialog: FocusHandle,
}

impl Render for Trapped {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.root)
            .on_key_down(minicode_ui::focus::traverse)
            .child(Button::primary("behind", "Behind"))
            .child(
                div()
                    .track_focus(&self.dialog)
                    .on_key_down(minicode_ui::focus::trap(self.dialog.clone()))
                    .child(Button::ghost("close", "Close"))
                    .child(Button::primary("save", "Save")),
            )
    }
}

#[gpui::test]
fn tab_inside_a_trap_wraps_around_its_own_controls(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (view, cx) = cx.add_window_view(|_, cx| Trapped {
        root: cx.focus_handle(),
        dialog: cx.focus_handle(),
    });
    cx.update(|window, cx| {
        let dialog = view.read(cx).dialog.clone();
        dialog.focus(window, cx);
    });
    cx.simulate_a11y_activation();
    let mut seen = Vec::new();
    for keys in ["tab", "tab", "tab", "shift-tab", "shift-tab"] {
        cx.simulate_keystrokes(keys);
        seen.push(focused(cx).unwrap_or_default());
    }
    assert_eq!(seen, ["Close", "Save", "Close", "Save", "Close"]);
}

struct SettingsControls {
    root: FocusHandle,
    toggled: bool,
    swatch: usize,
    segment: usize,
    disabled_clicks: usize,
}

impl Render for SettingsControls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use minicode_ui::controls::{
            Segmented, SegmentedLook, SwatchLook, Swatches, Toggle, ToggleLook,
        };
        use minicode_ui::{HugeIcon, IconButton};
        let theme = *minicode_ui::theme(cx);
        let toggle = cx.weak_entity();
        let swatch = cx.weak_entity();
        div()
            .track_focus(&self.root)
            .on_key_down(minicode_ui::focus::traverse)
            .child(
                IconButton::new(
                    "unavailable-forward",
                    HugeIcon::ChevronRight,
                    gpui::px(14.),
                    "Forward",
                )
                .disabled(true)
                .disabled_focusable(true)
                .on_click(cx.listener(|view, _, _, _| view.disabled_clicks += 1)),
            )
            .child(
                Toggle::new(
                    "toggle",
                    "Toggle",
                    self.toggled,
                    ToggleLook::minicode(&theme),
                )
                .on_change(move |value, _, cx| {
                    let _ = toggle.update(cx, |view, _| view.toggled = value);
                }),
            )
            .child(
                Swatches::new(
                    "swatches",
                    vec![(theme.accent, "Accent".into())],
                    Some(self.swatch),
                    SwatchLook::minicode(&theme),
                )
                .on_pick(move |index, _, cx| {
                    let _ = swatch.update(cx, |view, _| view.swatch = index);
                }),
            )
            .child(
                Segmented::new(
                    "segmented",
                    "Options",
                    vec![(0, "Manual".into()), (1, "Automatic".into())],
                    self.segment,
                    SegmentedLook::minicode(&theme),
                )
                .on_change(cx.listener(|view, index, _, _| view.segment = *index)),
            )
    }
}

#[gpui::test]
fn settings_controls_are_keyboard_reachable_and_disabled_navigation_stays_inert(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (view, cx) = cx.add_window_view(|_, cx| SettingsControls {
        root: cx.focus_handle(),
        toggled: false,
        swatch: 1,
        segment: 0,
        disabled_clicks: 0,
    });
    cx.update(|window, cx| {
        let root = view.read(cx).root.clone();
        root.focus(window, cx);
    });
    cx.simulate_a11y_activation();
    for label in ["Forward", "Toggle", "Accent", "Manual", "Automatic"] {
        cx.simulate_keystrokes("tab");
        assert_eq!(focused(cx).as_deref(), Some(label));
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").expect("Enter key"),
        });
    }
    view.read_with(cx, |view, _| {
        assert_eq!(view.disabled_clicks, 0);
        assert!(view.toggled);
        assert_eq!(view.swatch, 0);
        assert_eq!(view.segment, 1);
    });
}

struct Searching(Entity<Field>, Entity<Field>);

impl Render for Searching {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.0.clone()).child(self.1.clone())
    }
}

#[gpui::test]
fn a_search_field_reads_as_a_search_box_and_a_plain_one_as_a_text_input(cx: &mut TestAppContext) {
    cx.update(|cx| {
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: black(),
            selection: black(),
            caret: black(),
        });
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        let search = cx.new(|cx| {
            let mut search = Field::new(FieldKind::SingleLine, cx);
            search.set_label("Search");
            search.set_search();
            search
        });
        let plain = cx.new(|cx| {
            let mut plain = Field::new(FieldKind::SingleLine, cx);
            plain.set_label("Name");
            plain
        });
        Searching(search, plain)
    });
    cx.simulate_a11y_activation();
    assert_eq!(
        tree(cx).controls(),
        [
            Control::new("SearchInput", "Search"),
            Control::new("TextInput", "Name"),
        ]
    );
}

struct FieldTrap {
    root: FocusHandle,
    dialog: FocusHandle,
    field: Entity<Field>,
    field_first: bool,
    modal_tracks: Option<minicode_ui::modal::ModalFocus>,
}

impl Render for FieldTrap {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let close = Button::ghost("close", "Close");
        let dialog = div()
            .track_focus(&self.dialog)
            .on_key_down(minicode_ui::focus::trap(self.dialog.clone()));
        let dialog = if self.field_first {
            dialog.child(self.field.clone()).child(close)
        } else {
            dialog.child(close).child(self.field.clone())
        };
        let shown = match &self.modal_tracks {
            Some(tracked) => minicode_ui::modal::modal(
                window,
                cx,
                minicode_ui::modal::Modal {
                    id: "trap".into(),
                    scrim: black(),
                    ease: [0.2, 0.8, 0.2, 1.],
                    motion: minicode_ui::modal::Motion::Fade,
                    blur: None,
                    phase: minicode_ui::modal::Phase::Entering,
                    opening: 0,
                },
                tracked,
                dialog,
                |_, _| {},
            )
            .into_any_element(),
            None => dialog.into_any_element(),
        };
        div()
            .track_focus(&self.root)
            .on_key_down(minicode_ui::focus::traverse)
            .child(Button::primary("behind", "Behind"))
            .child(shown)
    }
}

#[derive(Clone, Copy)]
enum ModalTracks {
    Nothing,
    ItsOwnHandle,
}

fn field_trap(field_first: bool, cx: &mut TestAppContext) -> &mut VisualTestContext {
    field_trap_in(field_first, ModalTracks::Nothing, cx)
}

fn field_trap_in(
    field_first: bool,
    tracks: ModalTracks,
    cx: &mut TestAppContext,
) -> &mut VisualTestContext {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: black(),
            selection: black(),
            caret: black(),
        });
    });
    let (view, cx) = cx.add_window_view(move |_, cx| {
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Ask");
            field
        });
        let modal_tracks = match tracks {
            ModalTracks::Nothing => None,
            ModalTracks::ItsOwnHandle => Some(minicode_ui::modal::ModalFocus::new(cx)),
        };
        FieldTrap {
            root: cx.focus_handle(),
            dialog: cx.focus_handle(),
            field,
            field_first,
            modal_tracks,
        }
    });
    cx.update(|window, cx| {
        let field = view.read(cx).field.focus_handle(cx);
        window.focus(&field, cx);
    });
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn a_trap_wraps_from_its_last_field_to_its_first_control(cx: &mut TestAppContext) {
    let cx = field_trap(false, cx);
    assert_eq!(focused(cx).as_deref(), Some("Ask"));
    cx.simulate_keystrokes("tab");
    assert_eq!(focused(cx).as_deref(), Some("Close"));
}

#[gpui::test]
fn a_trap_wraps_back_from_its_first_field_to_its_last_control(cx: &mut TestAppContext) {
    let cx = field_trap(true, cx);
    assert_eq!(focused(cx).as_deref(), Some("Ask"));
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(cx).as_deref(), Some("Close"));
}

#[gpui::test]
fn a_modal_with_its_own_handle_keeps_the_trap_around_its_field(cx: &mut TestAppContext) {
    let cx = field_trap_in(true, ModalTracks::ItsOwnHandle, cx);
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(cx).as_deref(), Some("Close"));
}
