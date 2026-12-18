use gpui::{
    AnyElement, App, Context, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, Styled, StyledText, Window, div, prelude::FluentBuilder, px,
    relative,
};
use minicode_app_client::rules::catalog::{PickerKind, PickerSkill};
use minicode_app_client::rules::file_ranking::RankedFile;
use minicode_app_client::rules::note_mentions::is_note_mention_path;
use minicode_connection::minicode_protocol::automations::Automation;
use minicode_display::paths::looks_like_project;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::file_icon::{file_type_icon, folder_type_icon};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{frost, frost_border};
use minicode_ui::theme::theme;

use super::picker::PickerSource;
use super::{ComposerMenus, FILES_TRUNCATED, notes_enabled};
use crate::palette::utf16_highlights;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};

pub const SKILL_PICKER: &str = "skill-picker";
pub const MENTION_PICKER: &str = "mention-picker";
pub const AUTOMATION_PICKER: &str = "automation-picker";
const COMPLETIONS: &str = "composer-completions";
const SKILL_LIST: &str = "Commands and skills";
const MENTION_LIST: &str = "Files and notes";
const AUTOMATION_LIST: &str = "Automations";
const PAUSE_ICON: f32 = 13.;
const LIST_MAX: f32 = 240.;
const LIST_VIEWPORT: f32 = 0.4;
const LABEL: TextStep = PX_13;
const DETAIL: TextStep = PX_11;
const EMPTY: TextStep = PX_12;
const FILE_ROW: f32 = 32.;
const FILE_ICON: f32 = 15.;
const NOTE_ICON: f32 = 14.;

#[cfg(all(test, target_os = "macos"))]
mod tests;

pub(super) fn list_height(window: &Window) -> Pixels {
    px(LIST_MAX).min(window.viewport_size().height * LIST_VIEWPORT)
}

pub(super) fn surface(id: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let radius = RADIUS_DESKTOP.md;
    div()
        .id(id)
        .children(minicode_ui::locator::surface(cx, COMPLETIONS, id))
        .debug_selector(move || id.to_owned())
        .relative()
        .root_type()
        .overflow_hidden()
        .rounded(radius)
        .occlude()
        .child(frost(radius, cx))
        .child(frost_border(radius, cx))
}

fn empty(text: &'static str, cx: &App) -> AnyElement {
    div()
        .relative()
        .px(px(12.))
        .py(px(10.))
        .text_step(EMPTY)
        .text_color(theme(cx).text_tertiary)
        .child(text)
        .into_any_element()
}

fn matched(text: &str, positions: &[usize], active: bool, cx: &App) -> StyledText {
    let link = theme(cx).link;
    let highlights = if active {
        utf16_highlights(text, positions)
    } else {
        Vec::new()
    };
    StyledText::new(text.to_owned()).with_highlights(highlights.into_iter().map(|range| {
        (
            range,
            HighlightStyle {
                color: Some(link),
                ..HighlightStyle::default()
            },
        )
    }))
}

fn one_line_row() -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(FILE_ROW))
        .text_step(LABEL)
        .line_height(relative(1.))
        .font_weight(FontWeight::NORMAL)
}

fn skill_hint(skill: &PickerSkill) -> Option<String> {
    match &skill.kind {
        PickerKind::Native {
            input_hint: Some(hint),
            ..
        } if !hint.is_empty() => Some(hint.clone()),
        _ => None,
    }
}

impl ComposerMenus {
    fn render_skills(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let skills = self.ranked_skills();
        let query = self
            .slash()
            .map(|token| token.query.trim().to_owned())
            .unwrap_or_default();
        let look = *theme(cx);
        let truncated = self.catalog.truncated.then(|| {
            let text = match self.catalog.max_skills {
                Some(max) => format!("Skill list incomplete: max_skills={max}"),
                None => "Skill list incomplete".to_owned(),
            };
            div()
                .relative()
                .px(px(12.))
                .py(px(4.))
                .text_step(DETAIL)
                .text_color(look.text_tertiary)
                .child(text)
        });
        let body = if skills.is_empty() {
            empty(
                if query.is_empty() {
                    "No commands yet"
                } else {
                    "No matching commands or skills"
                },
                cx,
            )
        } else {
            let rows: Vec<AnyElement> = skills
                .into_iter()
                .enumerate()
                .map(|(index, skill)| {
                    let name = [
                        Some(format!("/{}", skill.invocation)),
                        Some(skill.description.clone()).filter(|text| !text.is_empty()),
                        skill_hint(&skill),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ");
                    let content = div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .py(px(6.))
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .text_step(LABEL)
                                .child(format!("/{}", skill.invocation)),
                        )
                        .when(!skill.description.is_empty(), |row| {
                            row.child(
                                div()
                                    .line_clamp(2)
                                    .text_step(DETAIL)
                                    .line_height(px(16.))
                                    .text_color(look.text_tertiary)
                                    .child(skill.description.clone()),
                            )
                        })
                        .children(skill_hint(&skill).map(|hint| {
                            div()
                                .line_clamp(2)
                                .text_step(DETAIL)
                                .text_color(look.text_faint)
                                .child(hint)
                        }));
                    self.picker_row(PickerSource::Skills, index, name, content, cx)
                })
                .collect();
            self.picker_list(PickerSource::Skills, SKILL_LIST, rows, window)
        };
        surface(SKILL_PICKER, cx)
            .child(body)
            .children(truncated)
            .into_any_element()
    }

    fn file_row(
        &self,
        index: usize,
        file: RankedFile,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let highlighted = index == self.list.active;
        let note = is_note_mention_path(&file.file.path);
        let relative_path = file.file.relative.clone();
        let slash = relative_path.rfind('/');
        let units_before = |end: usize| relative_path[..end].encode_utf16().count();
        let dir = match slash {
            Some(at) if !note => Some((relative_path[..at].to_owned(), units_before(at))),
            _ => None,
        };
        let name_offset = slash.map_or(0, |at| units_before(at) + 1);
        let name_positions: Vec<usize> = if note {
            file.positions.clone()
        } else {
            file.positions
                .iter()
                .filter(|position| **position >= name_offset)
                .map(|position| position - name_offset)
                .collect()
        };
        let icon = if note {
            Icon::new(HugeIcon::StickyNote, px(NOTE_ICON), look.text).into_any_element()
        } else if file.file.is_dir {
            folder_type_icon(&file.file.name, px(FILE_ICON))
        } else {
            file_type_icon(&file.file.name, px(FILE_ICON))
        };
        let display_name = if file.file.is_dir {
            format!("{}/", file.file.name)
        } else {
            file.file.name.clone()
        };
        let name = div()
            .min_w_0()
            .flex_1()
            .truncate()
            .when(highlighted, |name| name.text_color(look.link))
            .child(matched(&display_name, &name_positions, searching, cx));
        let trailing = if note {
            Some(
                div()
                    .flex_shrink_0()
                    .font_family(mono_family(cx))
                    .text_step(DETAIL)
                    .text_color(look.text_faint)
                    .child("Note")
                    .into_any_element(),
            )
        } else {
            dir.map(|(dir, slash_units)| {
                let positions: Vec<usize> = file
                    .positions
                    .iter()
                    .copied()
                    .filter(|position| *position < slash_units)
                    .collect();
                div()
                    .min_w_0()
                    .max_w(relative(0.45))
                    .truncate()
                    .font_family(mono_family(cx))
                    .text_step(DETAIL)
                    .text_color(look.text_faint)
                    .child(matched(&dir, &positions, searching, cx))
                    .into_any_element()
            })
        };
        let label = file.file.relative.clone();
        let content = one_line_row()
            .child(div().flex_shrink_0().child(icon))
            .child(name)
            .children(trailing);
        self.picker_row(PickerSource::Files, index, label, content, cx)
    }

    fn automation_row(
        &self,
        index: usize,
        automation: &Automation,
        query: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let highlighted = index == self.list.active;
        let name = automation.definition.name.clone();
        let needle = query.trim().to_lowercase();
        let lower = name.to_lowercase();
        let found = (!needle.is_empty() && lower.len() == name.len())
            .then(|| lower.find(&needle))
            .flatten()
            .filter(|start| name.is_char_boundary(*start));
        let positions: Vec<usize> = match found {
            Some(start) => {
                let before = name[..start].encode_utf16().count();
                (before..before + needle.encode_utf16().count()).collect()
            }
            None => Vec::new(),
        };
        let pause = crate::automations::status_look(automation, cx)
            .pause
            .map(|tone| {
                Icon::new(
                    HugeIcon::Pause,
                    px(PAUSE_ICON),
                    crate::automations::tone_colour(tone, &look),
                )
            });
        let content = one_line_row()
            .child(div().flex_shrink_0().child(Icon::new(
                minicode_ui::icon::AUTOMATION_ICON,
                px(FILE_ICON),
                look.text,
            )))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .when(highlighted, |name| name.text_color(look.link))
                    .child(matched(&name, &positions, true, cx)),
            )
            .children(pause.map(|pause| div().flex_shrink_0().child(pause)));
        self.picker_row(PickerSource::Automations, index, name, content, cx)
    }

    fn render_automations(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let query = self
            .automation_token(cx)
            .map(|token| token.query.clone())
            .unwrap_or_default();
        let rows: Vec<AnyElement> = self
            .ranked_automations(cx)
            .iter()
            .enumerate()
            .map(|(index, automation)| self.automation_row(index, automation, &query, cx))
            .collect();
        surface(AUTOMATION_PICKER, cx)
            .child(self.picker_list(PickerSource::Automations, AUTOMATION_LIST, rows, window))
            .into_any_element()
    }

    fn render_mentions(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let files = self.ranked_files(cx);
        let searching = self
            .mention(cx)
            .is_some_and(|token| !token.query.trim().is_empty());
        let notes = notes_enabled(cx);
        let loading = !self.files_listed
            && self
                .context
                .as_ref()
                .is_some_and(|context| looks_like_project(&context.execution_cwd));
        let body = if files.is_empty() {
            empty(
                match (loading, searching, notes) {
                    (true, _, _) => "Indexing files…",
                    (false, true, true) => "No matching files or notes",
                    (false, true, false) => "No matching files or folders",
                    (false, false, true) => "No files or notes found",
                    (false, false, false) => "No files or folders found",
                },
                cx,
            )
        } else {
            let rows: Vec<AnyElement> = files
                .into_iter()
                .enumerate()
                .map(|(index, file)| self.file_row(index, file, searching, cx))
                .collect();
            self.picker_list(PickerSource::Files, MENTION_LIST, rows, window)
        };
        let truncated = self.files_truncated.then(|| {
            div()
                .px(px(12.))
                .py(px(8.))
                .text_step(PX_12)
                .text_color(theme(cx).text_tertiary)
                .child(FILES_TRUNCATED)
        });
        div()
            .child(surface(MENTION_PICKER, cx).child(body))
            .children(truncated)
            .into_any_element()
    }
}

impl Render for ComposerMenus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.mcp_open() {
            return self.render_mcp(window, cx);
        }
        if self.folders_open() {
            return self.render_folders(window, cx);
        }
        match self.source(cx) {
            Some(PickerSource::Skills) => self.render_skills(window, cx),
            Some(PickerSource::Files) => self.render_mentions(window, cx),
            Some(PickerSource::Automations) => self.render_automations(window, cx),
            None => div().into_any_element(),
        }
    }
}
