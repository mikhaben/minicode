use gpui::{
    AnyElement, Context, FontWeight, KeyDownEvent, Role, SharedString, Window, div, prelude::*, px,
};
use minicode_app_client::rules::automation_drafts::GRACE_OPTIONS;
use minicode_app_client::rules::automation_status::{StatusFacts, automation_status_look};
use minicode_connection::minicode_protocol::automations::{Automation, AutomationTriggerKind};
use minicode_connection::minicode_protocol::sessions::RuntimeMode;
use minicode_connection::minicode_protocol::settings::FallbackModel;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Select, SelectLook, SettingsGroup};
use minicode_ui::focus::{self, TracksButton};
use minicode_ui::icon::HugeIcon;
use minicode_ui::locator::{Target, locator};
use minicode_ui::type_scale::{LEADING_TIGHT, PX_11, PX_12, PX_13, PX_20, TextStep, TypeScaled};
use minicode_ui::{Button, ButtonSize, IconButton};

use super::AutomationsView;
use super::editor::{
    Editor, EditorTab, PROMPT_PREVIEW_LINES, needs_chat, prompt_is_long, prompt_preview,
};

pub const SETTINGS_TAB: &str = "Settings";
pub const HISTORY_TAB: &str = "Run history";
pub use minicode_app_client::rules::automations::RUN_NOW;
pub const PAUSE: &str = "Pause";
pub const RESUME: &str = "Resume";
pub const DELETE: &str = "Delete automation";
pub const COPY_ID: &str = "Copy automation ID";
pub const CHOOSE_DELIVERY_FIRST: &str = "Choose where its runs go first";
pub const CHOOSE_CHAT_FIRST: &str = "Choose a chat first";
pub const NAME_AND_INSTRUCTIONS_FIRST: &str = "Add a name and instructions first";
pub const FULL_ACCESS_HINT: &str =
    "Runs unattended with full access. Skills, @file references, and built-in commands work here.";
pub const NO_FALLBACKS: &str = "No fallback models";
const FALLBACK_MODELS: &str = "Fallback models";
pub const MISSED_RUN: &str = "If a run is missed";
pub const SHOW_MORE: &str = "Show more";
pub const SHOW_LESS: &str = "Show less";
const PROMPT_COLLAPSED_HEIGHT: f32 = 100.;
const PROMPT_PREVIEW_LINE: f32 = 1.5;
const PAGE_MAX: f32 = 1024.;
const PAGE_X: f32 = 32.;
const PAGE_TOP: f32 = 20.;
const PAGE_BOTTOM: f32 = 40.;
const HEADER_GAP: f32 = 10.;
const TITLE_GAP: f32 = 24.;
const BUTTONS_GAP: f32 = 8.;
const NAME: TextStep = PX_20.with_leading(LEADING_TIGHT);
const TABS_HEIGHT: f32 = 36.;
const TABS_GAP: f32 = 16.;
const UNDERLINE: f32 = 2.;
const NO_TABS_BOTTOM: f32 = 10.;
const SECTIONS_GAP: f32 = 32.;
const SECTION_X: f32 = 4.;
const BOX_TOP: f32 = 12.;
const ROW_X: f32 = 16.;
const ROW_Y: f32 = 10.;
const ROW_GAP: f32 = 16.;
const HINT_TOP: f32 = 2.;
const PROMPT_PAD: f32 = 12.;
const PICKERS_PAD: f32 = 8.;
const PICKERS_GAP: f32 = 4.;
const NOTE_TOP: f32 = 8.;
const ICON: f32 = 14.;
const PILL_WIDTH: f32 = 220.;

pub(super) fn select_look(theme: &Theme) -> SelectLook {
    SelectLook {
        max_width: px(PILL_WIDTH),
        ..SelectLook::minicode(theme)
    }
}

pub(super) fn section_title(title: impl Into<SharedString>, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(SECTION_X))
        .text_step(PX_12)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_tertiary)
        .child(title.into())
}

pub(super) fn settings_row(
    label: &'static str,
    hint: Option<&'static str>,
    control: impl IntoElement,
    theme: &Theme,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(ROW_GAP))
        .px(px(ROW_X))
        .py(px(ROW_Y))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .text_step(PX_12)
                        .text_color(theme.text_secondary)
                        .child(label),
                )
                .children(hint.map(|hint| {
                    div()
                        .mt(px(HINT_TOP))
                        .text_step(PX_11)
                        .text_color(theme.text_faint)
                        .child(hint)
                })),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

pub(super) fn rows_box(rows: Vec<AnyElement>, theme: &Theme) -> impl IntoElement {
    let count = rows.len();
    div()
        .mt(px(BOX_TOP))
        .rounded(RADIUS_DESKTOP.sm)
        .border_1()
        .border_color(theme.stroke_control)
        .children(rows.into_iter().enumerate().map(move |(index, row)| {
            div()
                .when(index > 0 && index < count, |row| {
                    row.border_t_1().border_color(theme.stroke_separator)
                })
                .child(row)
        }))
}

fn activates(event: &KeyDownEvent) -> bool {
    matches!(event.keystroke.key.as_str(), "enter" | "space")
}

impl AutomationsView {
    fn page_tab(
        &self,
        tab: EditorTab,
        label: &'static str,
        selected: bool,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = SharedString::from(format!(
            "automation-tab-{}",
            label.to_lowercase().replace(' ', "-")
        ));
        let handle = focus::tab_stop(id.clone(), window, cx);
        let ring = handle
            .is_focus_visible(window)
            .then(|| focus::ring(RADIUS_DESKTOP.xs, px(0.), theme.accent));
        let hover = theme.text;
        div()
            .id(id.clone())
            .relative()
            .children(locator(cx, Target::Press, Some(id), label.into()))
            .named(Role::Tab, label)
            .aria_selected(selected)
            .track_button(&handle)
            .cursor_pointer()
            .flex()
            .h(px(TABS_HEIGHT))
            .items_center()
            .text_step(PX_12)
            .line_height(gpui::relative(1.))
            .text_color(if selected {
                theme.text
            } else {
                theme.text_tertiary
            })
            .when(!selected, move |tab| {
                tab.hover(move |tab| tab.text_color(hover))
            })
            .on_click(cx.listener(move |view, _, _, cx| view.set_tab(tab, cx)))
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                if activates(event) {
                    cx.stop_propagation();
                    view.set_tab(tab, cx);
                }
            }))
            .child(label)
            .children(selected.then(|| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(UNDERLINE))
                    .bg(theme.text)
            }))
            .children(ring)
    }

    fn editor_buttons(
        &self,
        editor: &Editor,
        automation: Option<&Automation>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(BUTTONS_GAP));
        if editor.is_new() {
            let blocked = !self.can_save();
            let create = Button::primary("automation-save", "Create")
                .loading(self.saving)
                .disabled(blocked)
                .on_click(cx.listener(|view, _, _, cx| view.save_editor(cx)));
            let create = match (blocked, needs_chat(editor)) {
                (true, true) => create.tooltip(CHOOSE_CHAT_FIRST),
                (true, false) => create.tooltip(NAME_AND_INSTRUCTIONS_FIRST),
                _ => create,
            };
            return row
                .child(
                    Button::ghost("automation-cancel", "Cancel")
                        .on_click(cx.listener(|view, _, _, cx| view.close_editor(cx))),
                )
                .child(create)
                .into_any_element();
        }
        let copy = IconButton::new(
            "automation-copy-id",
            if self.copied {
                HugeIcon::Check
            } else {
                HugeIcon::Copy
            },
            px(ICON),
            if self.copied { "Copied" } else { COPY_ID },
        )
        .on_click(cx.listener(|view, _, _, cx| view.copy_id(cx)));
        let delete = IconButton::new("automation-delete", HugeIcon::Trash2, px(ICON), DELETE)
            .danger(true)
            .on_click(cx.listener(|view, _, window, cx| view.ask_delete(window, cx)));
        let row = row.child(copy).child(delete);
        if editor.dirty {
            let save = Button::primary("automation-save", "Save")
                .loading(self.saving)
                .disabled(!self.can_save())
                .on_click(cx.listener(|view, _, _, cx| view.save_editor(cx)));
            let save = if needs_chat(editor) {
                save.tooltip(CHOOSE_CHAT_FIRST)
            } else {
                save
            };
            return row
                .child(save)
                .child(
                    Button::outline("automation-reset", "Reset")
                        .on_click(cx.listener(|view, _, _, cx| view.close_editor(cx))),
                )
                .into_any_element();
        }
        let Some(automation) = automation else {
            return row.into_any_element();
        };
        let look = automation_status_look(&StatusFacts::of(automation), &self.now());
        let enabled = automation.definition.enabled;
        let id = automation.definition.id.clone();
        let running = self.running();
        let run = Button::outline("automation-run-now", RUN_NOW)
            .icon(HugeIcon::Play)
            .loading(running)
            .disabled(running || look.broken)
            .on_click(cx.listener(|view, _, _, cx| view.run_now(cx)));
        let run = if look.broken {
            run.tooltip(CHOOSE_DELIVERY_FIRST)
        } else {
            run
        };
        let pause = Button::outline("automation-pause", if enabled { PAUSE } else { RESUME })
            .icon(if enabled {
                HugeIcon::Pause
            } else {
                HugeIcon::Play
            })
            .disabled(!enabled && look.broken)
            .on_click(cx.listener(move |view, _, _, cx| view.set_enabled(&id, !enabled, cx)));
        let pause = if !enabled && look.broken {
            pause.tooltip(CHOOSE_DELIVERY_FIRST)
        } else {
            pause
        };
        row.child(run).child(pause).into_any_element()
    }

    fn instructions(
        &self,
        editor: &Editor,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (button, card) = editor.models.update(cx, |picker, cx| {
            (
                picker.render_model_button(theme, window, cx),
                picker.render_model_card(theme, window, cx),
            )
        });
        let long = prompt_is_long(&editor.draft.prompt);
        let collapsed = long && !editor.prompt_expanded;
        let prompt_body: AnyElement = if collapsed {
            let preview_text = prompt_preview(&editor.draft.prompt);
            div()
                .id("automation-prompt-preview")
                .debug_selector(|| "automation-prompt-preview".to_owned())
                .named(Role::Button, "Edit instructions")
                .cursor_text()
                .w_full()
                .p(px(PROMPT_PAD))
                .on_click(cx.listener(|view, _, window, cx| view.edit_prompt(window, cx)))
                .child(
                    div()
                        .w_full()
                        .max_h(px(PROMPT_COLLAPSED_HEIGHT))
                        .overflow_hidden()
                        .text_step(PX_13)
                        .line_height(gpui::relative(PROMPT_PREVIEW_LINE))
                        .text_color(theme.text_secondary)
                        .line_clamp(PROMPT_PREVIEW_LINES)
                        .text_ellipsis()
                        .child(preview_text),
                )
                .into_any_element()
        } else {
            div()
                .p(px(PROMPT_PAD))
                .text_step(PX_13)
                .child(editor.prompt.clone())
                .into_any_element()
        };
        let toggle = long.then(|| {
            let expanded = editor.prompt_expanded;
            Button::quiet(
                "automation-prompt-toggle",
                if expanded { SHOW_LESS } else { SHOW_MORE },
            )
            .size(ButtonSize::Compact)
            .icon(if expanded {
                HugeIcon::ChevronUp
            } else {
                HugeIcon::ChevronDown
            })
            .on_click(cx.listener(move |view, _, _, cx| view.set_prompt_expanded(!expanded, cx)))
        });
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("Instructions", theme))
                    .children(toggle),
            )
            .child(
                div()
                    .debug_selector(|| "automation-prompt-box".to_owned())
                    .mt(px(BOX_TOP))
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(theme.stroke_control)
                    .bg(theme.fill_subtle)
                    .child(prompt_body)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(PICKERS_GAP))
                            .px(px(PICKERS_PAD))
                            .pb(px(PICKERS_PAD))
                            .children(button)
                            .child(editor.models.clone())
                            .children(card)
                            .child(editor.access.clone()),
                    ),
            )
            .children(
                (editor.draft.runtime_mode == RuntimeMode::FullAccess).then(|| {
                    div()
                        .debug_selector(|| "automation-full-access-hint".to_owned())
                        .mt(px(NOTE_TOP))
                        .px(px(SECTION_X))
                        .text_step(PX_11)
                        .text_color(theme.text_faint)
                        .child(FULL_ACCESS_HINT)
                }),
            )
    }

    fn fallback_section(
        &self,
        editor: &Editor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = editor.draft.fallback_models.clone().unwrap_or_default();
        let primary = FallbackModel {
            harness: editor.draft.harness,
            model: editor.draft.model.clone(),
            model_settings: editor.draft.model_settings.clone(),
        };
        let candidates = self.fallback_candidates(cx);
        let view = cx.weak_entity();
        let add = crate::fallback_chain::add_fallback_control(
            "automation-add-fallback",
            &list,
            &candidates,
            Some(&primary),
            false,
            move |list, _, cx| {
                let _gone = view.update(cx, |view, cx| {
                    view.edit(|draft| draft.fallback_models = Some(list), cx)
                });
            },
        );
        let group = SettingsGroup::new(crate::settings::remaining::look(cx));
        let group = if list.is_empty() {
            group.empty(NO_FALLBACKS)
        } else {
            group.child(editor.fallbacks.clone())
        };
        div()
            .debug_selector(|| "automation-fallbacks".to_owned())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title(FALLBACK_MODELS, theme))
                    .child(add),
            )
            .child(div().mt(px(BOX_TOP)).child(group))
            .into_any_element()
    }

    fn missed_run_box(
        &self,
        editor: &Editor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        editor
            .draft
            .triggers
            .iter()
            .any(|trigger| trigger.kind == AutomationTriggerKind::Time)
            .then(|| {
                let grace = editor.draft.missed_run_grace_minutes;
                let mut options = GRACE_OPTIONS
                    .iter()
                    .map(|(minutes, label)| (*minutes, SharedString::from(*label)))
                    .collect::<Vec<_>>();
                if !options.iter().any(|(minutes, _)| *minutes == grace) {
                    options.push((grace, format!("Run within {grace} minutes").into()));
                }
                let view = cx.weak_entity();
                rows_box(
                    vec![settings_row(
                        MISSED_RUN,
                        None,
                        Select::new(
                            "automation-grace",
                            MISSED_RUN,
                            options,
                            grace,
                            select_look(theme),
                        )
                        .on_change(move |minutes, _, cx| {
                            let minutes = *minutes;
                            let _gone = view.update(cx, |view, cx| {
                                view.edit(|draft| draft.missed_run_grace_minutes = minutes, cx)
                            });
                        }),
                        theme,
                    )],
                    theme,
                )
                .into_any_element()
            })
    }

    pub(super) fn editor_page(
        &self,
        editor: &Editor,
        automation: Option<&Automation>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let history = !editor.is_new();
        let showing_history = history && editor.tab == EditorTab::History;
        let tabs: AnyElement = if history {
            div()
                .id("automation-tabs")
                .named(Role::TabList, "Automation view")
                .flex()
                .h(px(TABS_HEIGHT))
                .gap(px(TABS_GAP))
                .child(self.page_tab(
                    EditorTab::Settings,
                    SETTINGS_TAB,
                    !showing_history,
                    theme,
                    window,
                    cx,
                ))
                .child(self.page_tab(
                    EditorTab::History,
                    HISTORY_TAB,
                    showing_history,
                    theme,
                    window,
                    cx,
                ))
                .into_any_element()
        } else {
            div().pb(px(NO_TABS_BOTTOM)).into_any_element()
        };
        let header = div()
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(PAGE_MAX))
                    .flex()
                    .flex_col()
                    .gap(px(HEADER_GAP))
                    .px(px(PAGE_X))
                    .pt(px(PAGE_TOP))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(TITLE_GAP))
                            .child(
                                div()
                                    .debug_selector(|| "automation-title".to_owned())
                                    .flex_1()
                                    .min_w_0()
                                    .text_step(NAME)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(editor.name.clone()),
                            )
                            .child(self.editor_buttons(editor, automation, cx)),
                    )
                    .child(tabs),
            );
        let body: AnyElement = match automation.filter(|_| showing_history) {
            Some(automation) => div()
                .mx_auto()
                .w_full()
                .max_w(px(PAGE_MAX))
                .px(px(PAGE_X))
                .pt(px(PAGE_TOP))
                .pb(px(PAGE_BOTTOM))
                .child(self.history(automation, theme, cx))
                .into_any_element(),
            None => {
                let banner = automation
                    .filter(|_| !editor.is_new())
                    .and_then(|automation| self.banner(automation, theme, cx));
                let missed = self.missed_run_box(editor, theme, cx);
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(PAGE_MAX))
                    .flex()
                    .flex_col()
                    .gap(px(SECTIONS_GAP))
                    .px(px(PAGE_X))
                    .pt(px(PAGE_TOP))
                    .pb(px(PAGE_BOTTOM))
                    .children(banner)
                    .child(
                        div()
                            .debug_selector(|| "automation-triggers".to_owned())
                            .child(section_title("Triggers", theme))
                            .child(self.triggers_section(editor, theme, window, cx))
                            .children(missed),
                    )
                    .child(self.instructions(editor, theme, window, cx))
                    .child(self.fallback_section(editor, theme, cx))
                    .child(self.run_section(editor, automation, theme, cx))
                    .into_any_element()
            }
        };
        div()
            .id("automation-editor")
            .debug_selector(|| "automation-editor".to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(header)
            .child(
                div()
                    .id("automation-detail")
                    .debug_selector(|| "automation-detail".to_owned())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.detail_scroll)
                    .child(body),
            )
            .into_any_element()
    }
}
