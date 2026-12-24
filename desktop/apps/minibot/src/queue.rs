use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use minicode_minibot_logic::rules::queue::{QueuedAutomation, QueuedCopy};
use minicode_theme::MiniTokens;
use minicode_ui::{Icon, LucideIcon};

use crate::conversation::{bubble, operation};
use crate::files;
use crate::live::{Live, RequestOutcome};
use crate::mascot;
use minicode_ui::a11y::Named;
use minicode_ui::photos::{self, File, OpenPhoto, Variant};
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, TextStep, TypeScaled};

const COLUMN_GAP: f32 = 8.;
const NOTE_GAP: f32 = 4.;
const NOTE_TEXT: TextStep = PX_12;
const SMALL_ICON: f32 = 15.;
const BUTTON_HEIGHT: f32 = 32.;
const BUTTON_PAD: f32 = 12.;
const BUTTON_GAP: f32 = 4.;
const BUTTON_TEXT: TextStep = PX_13;
const DISABLED_OPACITY: f32 = 0.4;
const RECEIPTS_GAP: f32 = 12.;
const PAUSE_GAP: f32 = 8.;
const PAUSE_TOP: f32 = 8.;
const PAUSE_TEXT: TextStep = PX_13;
const ASKED_PAD_X: f32 = 16.;
const ASKED_PAD_Y: f32 = 12.;
const ASKED_FROM_GAP: f32 = 8.;
const ASKED_FROM_TEXT: TextStep = PX_12;
const ASKED_TEXT: TextStep = PX_14;
const ASKED_LINE: f32 = 1.5;
const ASKED_FACE: f32 = 18.;
pub const DISCARD: &str = "Discard";
pub const RESUME: &str = "Resume";
pub const QUEUE_PAUSED: &str = "Queue paused";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Discard(String),
    Resume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub act: Act,
    pub key: String,
    pub enabled: bool,
    pub outcome: Option<RequestOutcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskedFace {
    Automation,
    Session(usize),
    Bot,
    Agent(minicode_minibot_logic::rules::agent_reports::Mascot),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub face: AskedFace,
    pub name: String,
    pub text: String,
}

pub fn asked(
    t: &MiniTokens,
    asked: &Asked,
    bot: Option<&minicode_connection::minicode_protocol::minibot::MinibotProfile>,
    body: AnyElement,
) -> AnyElement {
    let face = face(t, asked.face, bot, ASKED_FACE);
    div()
        .w_full()
        .min_w_0()
        .px(px(ASKED_PAD_X))
        .py(px(ASKED_PAD_Y))
        .rounded(t.r)
        .rounded_bl(t.r_tail)
        .bg(t.surface)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(ASKED_FROM_GAP))
                .h(px(24.))
                .text_color(t.ink3)
                .text_step(ASKED_FROM_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .child(face)
                .child(format!("{} asked", asked.name)),
        )
        .child(
            div()
                .mt(px(COLUMN_GAP))
                .text_color(t.ink)
                .text_step(ASKED_TEXT)
                .line_height(relative(ASKED_LINE))
                .child(body),
        )
        .into_any_element()
}

pub fn face(
    t: &MiniTokens,
    face: AskedFace,
    bot: Option<&minicode_connection::minicode_protocol::minibot::MinibotProfile>,
    size: f32,
) -> AnyElement {
    match face {
        AskedFace::Automation => {
            Icon::new(LucideIcon::Zap, px(SMALL_ICON), t.ink3).into_any_element()
        }
        AskedFace::Session(tone) => mascot::task_face(tone, px(size), t).into_any_element(),
        AskedFace::Agent(agent) => mascot::face(
            mascot::shape(Some(agent.shape)),
            minicode_theme::face_color(agent.color),
            px(size),
            t,
        )
        .into_any_element(),
        AskedFace::Bot => mascot::face(
            mascot::shape(bot.map(|bot| bot.shape.as_str())),
            mascot::profile_color(bot.map(|bot| bot.color.as_str()), t),
            px(size),
            t,
        )
        .into_any_element(),
    }
}

fn note(t: &MiniTokens, text: &str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(NOTE_GAP))
        .text_color(t.ink3)
        .text_step(NOTE_TEXT)
        .child(Icon::new(LucideIcon::Clock, px(SMALL_ICON), t.ink3))
        .child(text.to_owned())
}

pub fn button(t: &MiniTokens, action: &Action, live: &Entity<Live>) -> AnyElement {
    let label = match action.act {
        Act::Discard(_) => DISCARD,
        Act::Resume => RESUME,
    };
    let key = action.key.clone();
    let pill = div()
        .id(SharedString::from(key.clone()))
        .debug_selector(move || key.clone())
        .named(Role::Button, label)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(BUTTON_GAP))
        .min_h(px(BUTTON_HEIGHT))
        .px(px(BUTTON_PAD))
        .rounded_full()
        .bg(t.sunk)
        .text_color(t.ink)
        .text_step(BUTTON_TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(label);
    let pill = if action.enabled {
        let live = live.clone();
        let act = action.act.clone();
        pill.cursor_pointer()
            .hover(|pill| pill.bg(t.sunk2))
            .on_click(move |_, _, cx| {
                live.update(cx, |live, cx| match &act {
                    Act::Discard(queue_id) => live.discard_queued(queue_id, cx),
                    Act::Resume => live.resume_queue(cx),
                })
            })
    } else {
        pill.opacity(DISABLED_OPACITY)
    };
    div()
        .flex()
        .flex_col()
        .child(pill)
        .children(
            action
                .outcome
                .as_ref()
                .and_then(|outcome| operation(t, &action.key, outcome, live)),
        )
        .into_any_element()
}

pub fn queued_message(
    t: &MiniTokens,
    copy: &QueuedCopy,
    attached: &[File],
    discard: Option<&Action>,
    open: &OpenPhoto,
    open_file: &photos::OpenFile,
    live: &Entity<Live>,
) -> AnyElement {
    let text = copy.text.trim();
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(COLUMN_GAP))
        .when(!attached.is_empty(), |column| {
            column.child(photos::files_with_open(
                &files::look(t),
                attached,
                Variant::Sent,
                open,
                Some(open_file),
            ))
        })
        .when(!text.is_empty(), |column| {
            column.child(
                bubble(t)
                    .relative()
                    .child(minicode_ui::locator::probe(
                        minicode_ui::locator::Target::Surface,
                        Some("conversation-bubble".into()),
                        "Queued message".into(),
                    ))
                    .bg(t.sunk)
                    .text_color(t.ink)
                    .rounded_br(t.r_tail)
                    .child(text.to_owned()),
            )
        })
        .child(note(t, &copy.note))
        .children(discard.map(|action| button(t, action, live)))
        .into_any_element()
}

pub fn queued_automation(
    t: &MiniTokens,
    automation: &QueuedAutomation,
    discard: Option<&Action>,
    live: &Entity<Live>,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(COLUMN_GAP))
        .child(asked(
            t,
            &Asked {
                face: AskedFace::Automation,
                name: automation.name.clone(),
                text: automation.body.clone(),
            },
            None,
            gpui::StyledText::new(automation.body.clone()).into_any_element(),
        ))
        .children(automation.note.as_deref().map(|text| note(t, text)))
        .children(discard.map(|action| button(t, action, live)))
        .into_any_element()
}

pub fn queued_receipts(
    receipts: AnyElement,
    discard: Option<&Action>,
    t: &MiniTokens,
    live: &Entity<Live>,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(RECEIPTS_GAP))
        .child(div().flex_1().min_w_0().child(receipts))
        .children(discard.map(|action| button(t, action, live)))
        .into_any_element()
}

pub fn pause(t: &MiniTokens, resume: &Action, live: &Entity<Live>) -> AnyElement {
    div()
        .debug_selector(|| QUEUE_PAUSED.to_owned())
        .mt(px(PAUSE_TOP))
        .flex()
        .items_center()
        .gap(px(PAUSE_GAP))
        .text_color(t.ink3)
        .text_step(PAUSE_TEXT)
        .child(QUEUE_PAUSED)
        .child(button(t, resume, live))
        .into_any_element()
}
