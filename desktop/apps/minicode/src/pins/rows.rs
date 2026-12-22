use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, Role, SharedString, Stateful, div,
    prelude::*, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::orb::{Inks, OrbMotion};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_11_5, PX_12, PX_12_5, TextStep, TypeScaled};
use minicode_ui::{Orb, OrbState, TaskMark, orb_family, orb_palette};

use super::{
    NoteKind, NoteState, PinCall, STICKY_NOTES, SessionNote, SessionPins, is_dock_note,
    resolved_label,
};

const HEADING_TEXT: TextStep = PX_11;
const HEADING_X: f32 = 12.;
const HEADING_TOP: f32 = 8.;
const ROW_GAP: f32 = 10.;
const ROW_X: f32 = 12.;
const ROW_Y: f32 = 8.;
const FLOATING_ROW_LEFT: f32 = 16.;
const FLOATING_ROW_RIGHT: f32 = 12.;
const FLOATING_ROW_Y: f32 = 9.;
const FLOATING_ERROR_Y: f32 = 10.;
const FLOATING_RESOLVED_TOP: f32 = 6.;
const FLOATING_RESOLVED_BOTTOM: f32 = 8.;
const FLOATING_ORB_SIZE: f32 = 16.;
const FLOATING_ORB_TOP: f32 = 1.;
const KIND_ICON: f32 = 15.;
const KIND_TOP: f32 = 2.;
const NOTE_TEXT: TextStep = PX_12_5;
const NOTE_LINE: f32 = 18.;
const ACTIONS_GAP: f32 = 4.;
const BUTTON_HEIGHT: f32 = 24.;
const BUTTON_X: f32 = 8.;
const BUTTON_TEXT: TextStep = PX_12;
const DISMISS_SIZE: f32 = 20.;
const DISMISS_ICON: f32 = 12.;
const FOLD_HEIGHT: f32 = 28.;
const FOLD_ICON: f32 = 12.;
const FOLD_GAP: f32 = 4.;
const DISABLED: f32 = 0.4;
const RESOLVED_ALPHA: f32 = 0.7;
const OUTCOME_TEXT: TextStep = PX_11;
const FLOATING_FOLD_TEXT: TextStep = PX_11_5;

pub const DISMISS: &str = "Dismiss";

fn plain_button(id: String, label: SharedString, theme: &Theme) -> Stateful<Div> {
    let (bg, ink, hover) = (theme.fill_hover, theme.text_secondary, theme.fill_selected);
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .named(Role::Button, label.clone())
        .flex()
        .max_w_full()
        .items_center()
        .min_h(px(BUTTON_HEIGHT))
        .px(px(BUTTON_X))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(bg)
        .text_step(BUTTON_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(div().min_w_0().child(label))
        .reachable(minicode_outline(theme))
        .cursor_pointer()
        .hover(move |button| button.bg(hover))
}

fn note_icon(theme: &Theme) -> AnyElement {
    Icon::new(HugeIcon::Pin, px(KIND_ICON), theme.text_tertiary).into_any_element()
}

fn floating_note_lead(note: &SessionNote, theme: &Theme, cx: &gpui::App) -> AnyElement {
    if note.state != NoteState::Open {
        let family = orb_family(cx);
        let orb_id = format!("pin-note-orb-{}", note.id);
        let mark = if note.state == NoteState::Dismissed {
            TaskMark::Cancelled
        } else {
            TaskMark::Completed
        };
        return Orb::task(orb_id, mark)
            .size(px(FLOATING_ORB_SIZE))
            .family(family)
            .into_any_element();
    }
    note_icon(theme)
}

pub fn kind_name(kind: NoteKind) -> &'static str {
    match kind {
        NoteKind::Question => "Question",
        NoteKind::Decision => "Decision",
        NoteKind::Note | NoteKind::Unknown => "Sticky note",
    }
}

pub fn outcome(note: &SessionNote) -> String {
    let response = note
        .response
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let said = |verb: &str| match response {
        Some(text) => format!("{verb}: {text}"),
        None => verb.to_owned(),
    };
    match note.state {
        NoteState::Open => String::new(),
        NoteState::Answered => said("Answered"),
        NoteState::Approved => said("Approved"),
        NoteState::Changed => said("Changed"),
        NoteState::Dismissed => said("Dismissed"),
        NoteState::Resolved => said("Resolved by the agent"),
        NoteState::Unknown => said("Closed"),
    }
}

impl SessionPins {
    pub(super) fn pinned_section(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        self.render_notes_section(false, theme, cx)
    }

    pub(super) fn floating_notes_section(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        self.render_notes_section(true, theme, cx)
    }

    fn render_notes_section(
        &self,
        floating: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if let Some(error) = &self.feed_error {
            let error_ink: gpui::Hsla = if floating {
                Inks::for_palette(theme, orb_palette(cx))
                    .state_palette(OrbMotion::State(OrbState::Error), orb_family(cx))
                    .main
                    .into()
            } else {
                theme.failed
            };
            let lead = floating.then(|| {
                div()
                    .flex_none()
                    .size(px(FLOATING_ORB_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Orb::new("pins-notes-error-orb")
                            .state(OrbState::Error)
                            .size(px(FLOATING_ORB_SIZE))
                            .family(orb_family(cx))
                            .flat(),
                    )
            });
            return Some(
                div()
                    .id("pins-error")
                    .debug_selector(|| "pins-error".to_owned())
                    .role(Role::Alert)
                    .flex()
                    .items_center()
                    .gap(px(if floating { 8. } else { ACTIONS_GAP }))
                    .px(px(if floating { FLOATING_ROW_LEFT } else { ROW_X }))
                    .py(px(if floating { FLOATING_ERROR_Y } else { ROW_Y }))
                    .text_step(BUTTON_TEXT)
                    .text_color(error_ink)
                    .children(lead)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(format!("Sticky notes unavailable. {error}")),
                    )
                    .child(
                        plain_button("pins-retry".into(), "Retry".into(), theme)
                            .on_click(cx.listener(|pins, _, _, cx| pins.retry(cx))),
                    ),
            );
        }
        let dock_notes: Vec<&SessionNote> = self
            .notes
            .iter()
            .filter(|note| is_dock_note(note.kind))
            .collect();
        if dock_notes.is_empty() {
            return None;
        }
        let (open, resolved): (Vec<_>, Vec<_>) = dock_notes
            .into_iter()
            .partition(|note| note.state == NoteState::Open);
        let fold =
            (!resolved.is_empty()).then(|| self.resolved_fold(resolved.len(), floating, theme, cx));
        let resolved_rows = if self.resolved_open {
            resolved
                .iter()
                .rev()
                .map(|note| self.resolved_row(note, floating, theme, cx))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let heading = (!floating).then(|| {
            div()
                .px(px(HEADING_X))
                .pt(px(HEADING_TOP))
                .text_step(HEADING_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .child(STICKY_NOTES)
        });
        Some(
            div()
                .id("sticky-notes")
                .debug_selector(|| "sticky-notes".to_owned())
                .named(Role::Region, STICKY_NOTES)
                .flex()
                .flex_col()
                .children(heading)
                .children(
                    open.into_iter()
                        .enumerate()
                        .map(|(index, note)| self.open_row(note, index, floating, theme, cx)),
                )
                .children(fold)
                .children(resolved_rows)
                .children(self.dock_error().map(|error| {
                    div()
                        .id("pins-error")
                        .debug_selector(|| "pins-error".to_owned())
                        .role(Role::Alert)
                        .px(px(if floating { FLOATING_ROW_LEFT } else { ROW_X }))
                        .pb(px(ROW_Y))
                        .text_step(BUTTON_TEXT)
                        .text_color(theme.failed)
                        .child(error.to_owned())
                })),
        )
    }

    fn open_row(
        &self,
        note: &SessionNote,
        index: usize,
        floating: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = note.id.clone();
        let enabled = !self.pending.contains(&id);
        let dismiss = {
            let call = PinCall::Dismiss {
                note_id: id.clone(),
            };
            let (hover, ink) = (theme.fill_hover, theme.text);
            let selector = format!("pin-{id}-dismiss");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .named(Role::Button, DISMISS)
                .tooltip(tooltip(DISMISS))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(DISMISS_SIZE))
                .rounded(RADIUS_DESKTOP.sm)
                .text_color(theme.text_faint)
                .child(Icon::new(HugeIcon::X, px(DISMISS_ICON), theme.text_faint))
                .when(!enabled, |button| button.opacity(DISABLED))
                .when(enabled, |button| {
                    button
                        .reachable(minicode_outline(theme))
                        .cursor_pointer()
                        .hover(move |button| button.bg(hover).text_color(ink))
                        .on_click(cx.listener(move |pins, _, _, cx| {
                            pins.send(call.clone(), Vec::new(), cx)
                        }))
                })
        };
        let lead = if floating {
            div()
                .flex_none()
                .size(px(FLOATING_ORB_SIZE))
                .mt(px(FLOATING_ORB_TOP))
                .flex()
                .items_center()
                .justify_center()
                .child(floating_note_lead(note, theme, cx))
        } else {
            div().flex_none().mt(px(KIND_TOP)).child(note_icon(theme))
        };
        let selector = format!("pin-{id}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .named(
                Role::Group,
                format!("{}: {}", kind_name(note.kind), note.text),
            )
            .flex()
            .min_w_0()
            .items_start()
            .gap(px(ROW_GAP))
            .pl(px(if floating { FLOATING_ROW_LEFT } else { ROW_X }))
            .pr(px(if floating { FLOATING_ROW_RIGHT } else { ROW_X }))
            .py(px(if floating { FLOATING_ROW_Y } else { ROW_Y }))
            .when(floating && index > 0, |row| {
                row.border_t_1()
                    .border_color(theme.stroke_separator.opacity(0.45))
            })
            .child(lead)
            .child(
                div().flex().flex_col().flex_1().min_w_0().child(
                    div()
                        .text_step(NOTE_TEXT)
                        .line_height(px(NOTE_LINE))
                        .text_color(theme.text_secondary)
                        .child(note.text.clone()),
                ),
            )
            .child(dismiss)
            .into_any_element()
    }

    fn resolved_fold(
        &self,
        count: usize,
        floating: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.resolved_open;
        let (hover, ink) = (theme.fill_subtle, theme.text_secondary);
        div()
            .id("pins-resolved")
            .debug_selector(|| "pins-resolved".to_owned())
            .named(Role::Button, resolved_label(count))
            .aria_expanded(open)
            .reachable(minicode_outline(theme))
            .flex()
            .items_center()
            .gap(px(FOLD_GAP))
            .h(px(FOLD_HEIGHT))
            .px(px(if floating { FLOATING_ROW_LEFT } else { ROW_X }))
            .text_step(if floating {
                FLOATING_FOLD_TEXT
            } else {
                OUTCOME_TEXT
            })
            .text_color(theme.text_faint)
            .cursor_pointer()
            .hover(move |row| row.bg(hover).text_color(ink))
            .on_click(cx.listener(|pins, _, _, cx| {
                pins.resolved_open = !pins.resolved_open;
                cx.notify();
            }))
            .child(resolved_label(count))
            .child(Icon::new(
                if open {
                    HugeIcon::ChevronDown
                } else {
                    HugeIcon::ChevronRight
                },
                px(FOLD_ICON),
                theme.text_faint,
            ))
            .into_any_element()
    }

    fn resolved_row(
        &self,
        note: &SessionNote,
        floating: bool,
        theme: &Theme,
        cx: &gpui::App,
    ) -> AnyElement {
        let selector = format!("pin-{}", note.id);
        let lead = if floating {
            div()
                .flex_none()
                .size(px(FLOATING_ORB_SIZE))
                .mt(px(FLOATING_ORB_TOP))
                .flex()
                .items_center()
                .justify_center()
                .child(floating_note_lead(note, theme, cx))
        } else {
            div().flex_none().mt(px(KIND_TOP)).child(note_icon(theme))
        };
        div()
            .debug_selector(move || selector.clone())
            .flex()
            .min_w_0()
            .items_start()
            .gap(px(ROW_GAP))
            .px(px(if floating { FLOATING_ROW_LEFT } else { ROW_X }))
            .pt(px(if floating {
                FLOATING_RESOLVED_TOP
            } else {
                ROW_Y
            }))
            .pb(px(if floating {
                FLOATING_RESOLVED_BOTTOM
            } else {
                ROW_Y
            }))
            .opacity(RESOLVED_ALPHA)
            .child(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_step(if floating { BUTTON_TEXT } else { NOTE_TEXT })
                            .line_height(px(NOTE_LINE))
                            .text_color(theme.text_tertiary)
                            .child(note.text.clone()),
                    )
                    .child(
                        div()
                            .text_step(OUTCOME_TEXT)
                            .text_color(theme.text_faint)
                            .child(outcome(note)),
                    ),
            )
            .into_any_element()
    }
}
