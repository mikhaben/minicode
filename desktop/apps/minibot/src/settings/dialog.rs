use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FontWeight, IntoElement, MouseButton,
    Role, SharedString, Stateful, Window, anchored, deferred, div, point, prelude::*, px, relative,
};
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::field::Field;
use minicode_ui::focus;
use minicode_ui::modal::{self, Modal, ModalFocus};
use minicode_ui::type_scale::{PX_13, PX_14, PX_15, PX_19, TextStep, TypeScaled};
use minicode_ui::{Glyph, Icon, InputLook, RevealLook, TextInput};

use crate::pressable::Pressable;
use crate::states::ring;

const PRIORITY: usize = 30;
pub const CARD_WIDTH: f32 = 420.;
const LAYER_PAD: f32 = 24.;
const CARD_PAD: f32 = 24.;
const CARD_PAD_BOTTOM: f32 = 16.;
const CARD_GAP: f32 = 16.;
const TITLE_SIZE: TextStep = PX_19;
const TITLE_LINE: f32 = 1.25;
const TITLE_TRACK_EM: f32 = -0.01;
const BODY_SIZE: TextStep = PX_15;
const BODY_LINE: f32 = 1.45;
const BODY_PULL: f32 = 8.;
const ACTS_TOP: f32 = 4.;
const ACTS_GAP: f32 = 8.;
pub const ACT_HEIGHT: f32 = 50.;
const ACT_WEIGHT: FontWeight = FontWeight(650.);
const DISABLED_OPACITY: f32 = 0.45;
pub const OPTION_HEIGHT: f32 = 56.;
const OPTION_WEIGHT: FontWeight = FontWeight(560.);
const RADIO: f32 = 22.;
const RADIO_ON: f32 = 7.;
const RADIO_OFF: f32 = 1.5;
const DIVIDER_INSET: f32 = 16.;
const FIELD_HEIGHT: f32 = 50.;
const FIELD_PAD_TRAILING: f32 = 8.;
pub const FIELD_ICON: f32 = 34.;
const FIELD_GLYPH: f32 = 18.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Cancel,
    Plain,
    Yes,
    Danger,
}

pub struct Card(Stateful<Div>);

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.0.extend(elements);
    }
}

impl IntoElement for Card {
    type Element = Stateful<Div>;

    fn into_element(self) -> Self::Element {
        self.0
    }
}

pub fn layer(
    card: Card,
    look: &MiniTokens,
    window: &Window,
    cx: &App,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let viewport = window.viewport_size();
    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .id("settings-dialog-layer")
                .debug_selector(|| "settings-dialog-layer".into())
                .w(viewport.width)
                .h(viewport.height)
                .occlude()
                .children(minicode_ui::locator::surface(
                    cx,
                    "dialog",
                    "settings-dialog",
                ))
                .bg(look.dialog_backdrop)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| dismiss(window, cx))
                .flex()
                .items_center()
                .justify_center()
                .p(px(LAYER_PAD))
                .child(
                    div()
                        .w_full()
                        .max_w(px(CARD_WIDTH))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(card),
                ),
        ),
    )
    .with_priority(PRIORITY)
    .into_any_element()
}

pub struct Shown<'a> {
    pub modal: Modal,
    pub focus: &'a ModalFocus,
    pub trap: &'static str,
}

pub fn modal(
    card: Card,
    shown: Shown,
    window: &mut Window,
    cx: &mut App,
    dismiss: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let trap = focus::trapped(shown.trap, window, cx);
    modal::modal(
        window,
        cx,
        shown.modal,
        shown.focus,
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(LAYER_PAD))
            .child(
                trap.w_full()
                    .max_w(px(CARD_WIDTH))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(card),
            ),
        dismiss,
    )
    .into_any_element()
}

pub fn card(
    id: impl Into<SharedString>,
    heading: impl Into<SharedString>,
    look: &MiniTokens,
) -> Card {
    let id = id.into();
    let selector = id.clone();
    let heading = heading.into();
    let mut shadow = look.shadow_lg.clone();
    shadow.push(ring(look.line, 1., false));
    Card(
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .named(Role::Dialog, heading.clone())
            .w_full()
            .max_w(px(CARD_WIDTH))
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .pt(px(CARD_PAD))
            .px(px(CARD_PAD))
            .pb(px(CARD_PAD_BOTTOM))
            .rounded(look.r_xl)
            .bg(look.overlay)
            .shadow(shadow)
            .text_color(look.ink)
            .font_family(look.font_ui)
            .child(title(heading)),
    )
}

fn title(text: SharedString) -> Div {
    div()
        .text_step(TITLE_SIZE)
        .line_height(relative(TITLE_LINE))
        .letter_spacing(px(TITLE_SIZE.size() * TITLE_TRACK_EM))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

pub fn body(text: impl Into<SharedString>, look: &MiniTokens) -> Div {
    line(text, look).mt(px(-BODY_PULL))
}

pub fn line(text: impl Into<SharedString>, look: &MiniTokens) -> Div {
    div()
        .text_color(look.ink2)
        .text_step(BODY_SIZE)
        .line_height(relative(BODY_LINE))
        .child(text.into())
}

pub fn error(text: impl Into<SharedString>, look: &MiniTokens) -> Div {
    line(text, look).text_color(look.attn)
}

pub fn acts() -> Div {
    div().mt(px(ACTS_TOP)).flex().gap(px(ACTS_GAP))
}

pub fn stacked() -> Div {
    acts().flex_col()
}

pub fn answers(cancel: Stateful<Div>, main: Vec<Stateful<Div>>) -> Div {
    if main.len() == 1 {
        acts().child(cancel).children(main)
    } else {
        stacked().children(main).child(cancel)
    }
}

pub fn act(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    kind: Act,
    look: &MiniTokens,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    let (fill, ink) = match kind {
        Act::Cancel | Act::Plain => (look.sunk, look.ink),
        Act::Yes => (look.ink, look.bg),
        Act::Danger => (look.attn, look.attn_ink),
    };
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label.clone())
        .pressable(look)
        .w_full()
        .min_w_0()
        .h(px(ACT_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .rounded(look.r)
        .bg(fill)
        .text_color(ink)
        .text_step(PX_14)
        .font_weight(ACT_WEIGHT)
        .cursor_pointer()
        .child(label)
}

pub fn disabled(act: Stateful<Div>, disabled: bool) -> Stateful<Div> {
    act.when(disabled, |act| {
        act.opacity(DISABLED_OPACITY)
            .cursor_default()
            .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
            .capture_key_down(|_, _, cx| cx.stop_propagation())
            .capture_key_up(|_, _, cx| cx.stop_propagation())
    })
}

fn field_look(look: &MiniTokens) -> InputLook {
    InputLook {
        height: Some(px(FIELD_HEIGHT)),
        focus_border: Some(look.accent),
        ..InputLook::minibot(look)
    }
}

pub fn field(id: impl Into<ElementId>, field: Entity<Field>, look: &MiniTokens) -> TextInput {
    TextInput::new(id, field, field_look(look))
}

pub fn secret(
    id: impl Into<ElementId>,
    field: Entity<Field>,
    noun: impl Into<SharedString>,
    look: &MiniTokens,
) -> TextInput {
    TextInput::new(id, field, field_look(look)).secure(
        noun,
        RevealLook {
            inset: px(FIELD_PAD_TRAILING),
            size: px(FIELD_ICON),
            ..RevealLook::minibot(look)
        },
    )
}

pub fn value(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    trailing: impl IntoIterator<Item = Stateful<Div>>,
    look: &MiniTokens,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    let input = field_look(look);
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .flex()
        .items_center()
        .gap(input.gap)
        .h(px(FIELD_HEIGHT))
        .pl(input.padding_left)
        .pr(px(FIELD_PAD_TRAILING))
        .rounded(input.radius)
        .bg(look.sunk)
        .text_step(input.text_size)
        .text_color(input.ink)
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
        .children(trailing)
}

pub fn field_icon(
    id: impl Into<SharedString>,
    glyph: impl Into<Glyph>,
    label: impl Into<SharedString>,
    look: &MiniTokens,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    let hover = look.sunk2;
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label.into())
        .pressable(look)
        .flex_none()
        .size(px(FIELD_ICON))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(Icon::new(glyph, px(FIELD_GLYPH), look.ink3))
}

pub struct Confirm {
    pub title: String,
    pub body: String,
    pub yes: String,
    pub danger: bool,
    pub error: Option<String>,
}

pub struct Ids {
    pub card: &'static str,
    pub cancel: &'static str,
    pub yes: &'static str,
}

pub fn confirm(
    ids: Ids,
    confirm: &Confirm,
    look: &MiniTokens,
    cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    yes: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Card {
    card(ids.card, confirm.title.clone(), look)
        .child(body(confirm.body.clone(), look))
        .children(confirm.error.clone().map(|text| error(text, look)))
        .child(
            acts()
                .child(act(ids.cancel, "Cancel", Act::Cancel, look).on_click(cancel))
                .child(
                    act(
                        ids.yes,
                        confirm.yes.clone(),
                        if confirm.danger {
                            Act::Danger
                        } else {
                            Act::Yes
                        },
                        look,
                    )
                    .on_click(yes),
                ),
        )
}

pub type OnPick = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub struct Pick {
    pub id: SharedString,
    pub label: SharedString,
    pub note: Option<SharedString>,
    pub selected: bool,
}

pub fn options(
    id: impl Into<SharedString>,
    heading: impl Into<SharedString>,
    options: Vec<Pick>,
    look: &MiniTokens,
    pick: OnPick,
) -> Stateful<Div> {
    let line = look.line;
    let hover = look.sunk2;
    let last = options.len().saturating_sub(1);
    let radius = look.r;
    let rows = options.into_iter().enumerate().map(|(index, option)| {
        let selector = option.id.clone();
        let pick = pick.clone();
        div()
            .id(option.id.clone())
            .debug_selector(move || selector.to_string())
            .named(Role::Button, option.label.clone())
            .aria_toggled(if option.selected {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .pressable(look)
            .relative()
            .flex()
            .items_center()
            .gap_3()
            .min_h(px(OPTION_HEIGHT))
            .px_4()
            .py_2()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_step(PX_15)
                            .font_weight(OPTION_WEIGHT)
                            .child(option.label),
                    )
                    .children(
                        option
                            .note
                            .map(|note| div().text_step(PX_13).text_color(look.ink3).child(note)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .size(px(RADIO))
                    .rounded_full()
                    .shadow(vec![if option.selected {
                        ring(look.accent, RADIO_ON, true)
                    } else {
                        ring(look.line2, RADIO_OFF, true)
                    }]),
            )
            .when(index == 0, |row| row.rounded_t(radius))
            .when(index == last, |row| row.rounded_b(radius))
            .when(index > 0, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(DIVIDER_INSET))
                        .right(px(DIVIDER_INSET))
                        .h(px(1.))
                        .bg(line),
                )
            })
            .on_click(move |_, window, cx| pick(index, window, cx))
    });
    div()
        .id(id.into())
        .named(Role::Group, heading.into())
        .flex()
        .flex_col()
        .rounded(look.r)
        .bg(look.sunk)
        .children(rows)
}

pub fn choice(
    id: &'static str,
    heading: impl Into<SharedString>,
    picks: Vec<Pick>,
    look: &MiniTokens,
    pick: OnPick,
    cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Card {
    let heading = heading.into();
    card(id, heading.clone(), look)
        .child(options(format!("{id}-options"), heading, picks, look, pick))
        .child(
            acts().child(act(format!("{id}-cancel"), "Cancel", Act::Cancel, look).on_click(cancel)),
        )
}
