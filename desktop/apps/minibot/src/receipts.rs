use minibot_native::pressable::Pressable;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Transformation, div, prelude::*, px, radians,
    relative, svg,
};
use minicode_markdown::Document;
use minicode_minibot_logic::rules::agent_reports::AgentReceipt;
use minicode_theme::MiniTokens;
use minicode_ui::{Glyph, LucideIcon, Markdown, MarkdownLook, Ticked};

use crate::activity::{Fold, Folds, Toggle, status_words};
use crate::app::card_ring;
use crate::mascot;
use crate::subagent_panel::{FeedSubagents, OpenRun};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, PX_13, TextStep, TypeScaled};

const COLUMN_GAP: f32 = 8.;
const LINE_HEIGHT: f32 = 34.;
const LINE_PAD: f32 = 8.;
const LINE_GAP: f32 = 8.;
const LINE_TEXT: TextStep = PX_13;
const FACE: f32 = 20.;
const CHEVRON: f32 = 15.;
const MORE_GAP: f32 = 8.;
const BODY_PAD: f32 = 16.;
const TAG_PAD_X: f32 = 8.;
const TAG_PAD_Y: f32 = 2.;
const TAG_TEXT: TextStep = PX_12;
const OPEN_HEIGHT: f32 = 32.;
const OPEN_PAD: f32 = 12.;
const OPEN_GAP: f32 = 4.;
const OPEN_TEXT: TextStep = PX_13;
pub const OPEN_IN_SUBAGENTS: &str = "Open in Sub-agents";
pub const QUEUED: &str = "Queued";
pub const BODY_TEXT: minicode_ui::type_scale::TextStep = minicode_ui::type_scale::PX_14;
pub const BODY_LINE: f32 = 1.55;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: String,
    pub receipts: Vec<AgentReceipt>,
    pub queued: bool,
}

pub fn body_key(turn: &str, receipt: &AgentReceipt) -> String {
    format!("receipt:{turn}:{}", receipt.session_id)
}

#[allow(
    clippy::too_many_arguments,
    reason = "receipt presentation with its shared feed selection"
)]
pub fn receipts(
    t: &MiniTokens,
    group: &Group,
    bodies: &HashMap<String, Document>,
    look: Rc<MarkdownLook>,
    folds: &Folds,
    toggle: &Toggle,
    subagents: Option<&FeedSubagents>,
    selection: &minicode_ui::text_selection::Selection,
    links: Rc<minicode_ui::feed_links::ReplyLinks>,
    cwd: Option<String>,
    open_path: crate::file_preview::OpenPathFn,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(COLUMN_GAP))
        .min_w_0()
        .children(group.receipts.iter().map(|receipt| {
            let key = body_key(&group.id, receipt);
            let fold = Fold::Receipt(key.clone());
            let open = receipt.body.is_some() && folds.is_open(&fold);
            let body = open.then(|| bodies.get(&key)).flatten();
            let run = subagents.and_then(|feed| {
                feed.receipt_run(&receipt.session_id)
                    .map(|run| (run, feed.open.clone()))
            });
            let opener = run
                .clone()
                .map(|(run, open)| open_button(t, &key, run, open));
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_start()
                .child(line(
                    t,
                    &key,
                    receipt,
                    open,
                    fold,
                    toggle,
                    group.queued,
                    run,
                ))
                .children(body.map(|document| {
                    div()
                        .mt(px(MORE_GAP))
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(MORE_GAP))
                        .child(
                            div()
                                .debug_selector({
                                    let key = key.clone();
                                    move || format!("{key}-body")
                                })
                                .w_full()
                                .min_w_0()
                                .p(px(BODY_PAD))
                                .rounded(t.r)
                                .bg(t.surface)
                                .shadow(vec![card_ring(t)])
                                .child(
                                    Markdown::new(
                                        SharedString::from(format!("{key}-markdown")),
                                        document.blocks().to_vec(),
                                        look.clone(),
                                    )
                                    .selectable(selection.clone(), format!("{key}-markdown"))
                                    .link_root(cwd.as_deref(), None)
                                    .link_references(links.clone())
                                    .web_context_menu()
                                    .on_code_path({
                                        let open_path = open_path.clone();
                                        move |path, window, cx| open_path(path, window, cx)
                                    })
                                    .on_copy(|code, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code.to_owned(),
                                        ))
                                    }),
                                ),
                        )
                        .children(opener)
                }))
        }))
        .into_any_element()
}

#[expect(
    clippy::too_many_arguments,
    reason = "a receipt line draws from its receipt, fold, toggle, queue state and open run"
)]
fn line(
    t: &MiniTokens,
    key: &str,
    receipt: &AgentReceipt,
    open: bool,
    fold: Fold,
    toggle: &Toggle,
    queued: bool,
    run: Option<(String, OpenRun)>,
) -> AnyElement {
    let mut label = format!("Report from {}, {}", receipt.title, receipt.view.work.label);
    if queued {
        label.push_str(&format!(", {QUEUED}"));
    }
    let words = Ticked {
        current: receipt.view.work.clone(),
        previous: None,
        slide: 0.,
    };
    let selector = key.to_owned();
    let row = div()
        .id(SharedString::from(key.to_owned()))
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .gap(px(LINE_GAP))
        .max_w(relative(1.))
        .min_h(px(LINE_HEIGHT))
        .ml(px(-LINE_PAD))
        .px(px(LINE_PAD))
        .rounded(t.r_sm)
        .text_color(t.ink2)
        .text_step(LINE_TEXT)
        .when(open, |row| row.bg(t.surface))
        .child(mascot::face(
            mascot::shape(Some(receipt.mascot.shape)),
            minicode_theme::face_color(receipt.mascot.color),
            px(FACE),
            t,
        ))
        .child(
            div()
                .debug_selector({
                    let key = key.to_owned();
                    move || format!("{key}-title")
                })
                .min_w_0()
                .truncate()
                .text_color(t.ink)
                .font_weight(FontWeight::SEMIBOLD)
                .child(receipt.title.clone()),
        )
        .child(status_words(t, &receipt.view, &words, LINE_TEXT, key))
        .when(queued, |row| row.child(queued_tag(t)));
    if receipt.body.is_none() {
        let Some((run, open_run)) = run else {
            return row.into_any_element();
        };
        return row
            .pressable(t)
            .named(Role::Button, label)
            .cursor_pointer()
            .hover(|row| row.bg(t.surface))
            .on_click(move |_, window, cx| open_run(Some(run.clone()), window, cx))
            .child(right_chevron(t))
            .into_any_element();
    }
    let toggle = toggle.clone();
    row.named(Role::Button, label)
        .pressable(t)
        .cursor_pointer()
        .hover(|row| row.bg(t.surface))
        .on_click(move |_, window, cx| toggle(fold.clone(), window, cx))
        .child(chevron(t, open))
        .into_any_element()
}

fn queued_tag(t: &MiniTokens) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(TAG_PAD_X))
        .py(px(TAG_PAD_Y))
        .rounded_full()
        .bg(t.sunk)
        .text_color(t.ink2)
        .text_step(TAG_TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .child(QUEUED)
}

fn chevron(t: &MiniTokens, open: bool) -> impl IntoElement {
    let glyph = Glyph::from(LucideIcon::ChevronDown);
    let turned = if open { std::f32::consts::PI } else { 0. };
    svg()
        .path(glyph.asset_path(glyph.default_stroke()))
        .size(px(CHEVRON))
        .flex_none()
        .text_color(t.ink3)
        .with_transformation(Transformation::rotate(radians(turned)))
}

fn right_chevron(t: &MiniTokens) -> impl IntoElement {
    let glyph = Glyph::from(LucideIcon::ChevronRight);
    svg()
        .path(glyph.asset_path(glyph.default_stroke()))
        .size(px(CHEVRON))
        .flex_none()
        .text_color(t.ink3)
}

fn open_button(t: &MiniTokens, key: &str, run: String, open: OpenRun) -> AnyElement {
    let selector = format!("{key}-open");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .pressable(t)
        .flex()
        .items_center()
        .gap(px(OPEN_GAP))
        .min_h(px(OPEN_HEIGHT))
        .px(px(OPEN_PAD))
        .rounded_full()
        .bg(t.sunk)
        .hover(|button| button.bg(t.sunk2))
        .text_color(t.ink)
        .text_step(OPEN_TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .on_click(move |_, window, cx| open(Some(run.clone()), window, cx))
        .child(OPEN_IN_SUBAGENTS)
        .child(right_chevron(t))
        .into_any_element()
}
