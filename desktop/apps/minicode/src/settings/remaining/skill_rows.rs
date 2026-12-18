use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{AnyElement, Context, IntoElement, SharedString, Window, div, list, prelude::*, px};
use minicode_app_client::rules::catalog::PickerKind;
use minicode_app_client::rules::skill_list::{skill_groups, skill_harnesses};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{TracksButton, tab_stop};
use minicode_ui::icon::HugeIcon;
use minicode_ui::list::{Row, RowList};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

use super::{PageEdge, Tools};
use crate::settings::view::{PAGE_BOTTOM, PAGE_WIDTH, page_padding};

const OVERDRAW: f32 = 600.;
const ESTIMATED_ROW: f32 = 64.;
const SECTION_GAP: f32 = 24.;
const GROUP_GAP: f32 = 10.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SkillKey {
    Lead,
    State,
    Toolbar,
    Empty,
    Group(String),
    Skill(String),
    Truncated,
    Error,
    Trail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SkillRow {
    Lead,
    State,
    Toolbar,
    Empty,
    Group(usize),
    Skill {
        skill: usize,
        first: bool,
        last: bool,
    },
    Truncated,
    Error,
    Trail,
}

pub(super) fn skill_list() -> RowList<SkillKey> {
    RowList::with_uniform_item_height(px(OVERDRAW), px(ESTIMATED_ROW))
}

fn hashed(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Tools {
    fn sync_skills(&mut self, state: bool, cx: &Context<Self>) {
        let query = self.query.read(cx).text().trim().to_lowercase();
        let mut hasher = DefaultHasher::new();
        (&query, state, self.error.is_some()).hash(&mut hasher);
        if let Some(catalog) = &self.skills {
            (catalog.truncated, catalog.max_skills, catalog.skills.len()).hash(&mut hasher);
            for skill in &catalog.skills {
                (&skill.name, &skill.description).hash(&mut hasher);
                if let PickerKind::File { path, .. } = &skill.kind {
                    path.hash(&mut hasher);
                }
            }
        }
        let fingerprint = hasher.finish();
        if self.listed_for == Some(fingerprint) {
            return;
        }
        self.listed_for = Some(fingerprint);
        self.filtered = self
            .skills
            .as_ref()
            .map(|catalog| {
                catalog
                    .skills
                    .iter()
                    .filter(|skill| {
                        query.is_empty()
                            || skill.name.to_lowercase().contains(&query)
                            || skill.description.to_lowercase().contains(&query)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let mut shown = vec![(SkillKey::Lead, SkillRow::Lead, 0)];
        if state {
            shown.push((SkillKey::State, SkillRow::State, 0));
        }
        shown.push((SkillKey::Toolbar, SkillRow::Toolbar, 0));
        let mut titles = Vec::new();
        match &self.skills {
            Some(catalog) => {
                let groups = skill_groups(&self.filtered);
                if groups.is_empty() {
                    shown.push((
                        SkillKey::Empty,
                        SkillRow::Empty,
                        hashed(catalog.skills.is_empty()),
                    ));
                }
                for group in groups {
                    let paths: Vec<(usize, String)> = group
                        .skills
                        .iter()
                        .filter_map(|skill| match &skill.kind {
                            PickerKind::File { path, .. } => self
                                .filtered
                                .iter()
                                .position(|shown| std::ptr::eq(shown, *skill))
                                .map(|index| (index, path.clone())),
                            _ => None,
                        })
                        .collect();
                    shown.push((
                        SkillKey::Group(group.title.to_string()),
                        SkillRow::Group(titles.len()),
                        0,
                    ));
                    titles.push(group.title.to_string());
                    let last = paths.len().saturating_sub(1);
                    for (at, (skill, path)) in paths.into_iter().enumerate() {
                        let described = !self.filtered[skill].description.is_empty();
                        shown.push((
                            SkillKey::Skill(path),
                            SkillRow::Skill {
                                skill,
                                first: at == 0,
                                last: at == last,
                            },
                            hashed((described, at == 0, at == last)),
                        ));
                    }
                }
                if catalog.truncated {
                    shown.push((SkillKey::Truncated, SkillRow::Truncated, 0));
                }
                if !catalog.skills.is_empty() && self.error.is_some() {
                    shown.push((SkillKey::Error, SkillRow::Error, 0));
                }
            }
            None => shown.push((
                SkillKey::Empty,
                SkillRow::Empty,
                hashed(self.error.is_some()),
            )),
        }
        shown.push((SkillKey::Trail, SkillRow::Trail, 0));
        self.groups = titles;
        self.shown = shown.iter().map(|(_, row, _)| *row).collect();
        self.listed.sync(
            shown
                .into_iter()
                .map(|(key, _, signature)| Row { key, signature })
                .collect(),
        );
    }

    pub(super) fn render_skills(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let held = self.skills.is_some() || self.servers.is_some();
        let state = super::super::state_text(&self.machine, held, cx).is_some();
        self.sync_skills(state, cx);
        div()
            .relative()
            .size_full()
            .child(
                list(
                    self.listed.state().clone(),
                    cx.processor(|page, row, window, cx| page.skill_row(row, window, cx)),
                )
                .size_full(),
            )
            .child(self.listed.scrollbar())
            .children(self.dialog(cx))
            .into_any_element()
    }

    fn skill_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (pad_x, pad_top) = page_padding(window);
        let column = div().w_full().max_w(px(PAGE_WIDTH)).mx_auto().px(pad_x);
        let shown = self.shown[row];
        let gap = match (shown, self.shown.get(row.wrapping_sub(1))) {
            (SkillRow::Lead | SkillRow::Trail | SkillRow::Skill { .. }, _) => px(0.),
            (_, Some(SkillRow::Lead)) => px(0.),
            _ => px(SECTION_GAP),
        };
        let column = column.pt(gap);
        let body = match shown {
            SkillRow::Lead => {
                let lead = self
                    .page
                    .clone()
                    .and_then(|page| page(PageEdge::Lead, window, cx));
                return column.pt(pad_top).children(lead).into_any_element();
            }
            SkillRow::Trail => {
                let trail = self
                    .page
                    .clone()
                    .and_then(|page| page(PageEdge::Trail, window, cx));
                return column
                    .pb(px(PAGE_BOTTOM))
                    .children(trail)
                    .into_any_element();
            }
            SkillRow::State => {
                let held = self.skills.is_some() || self.servers.is_some();
                div()
                    .children(super::super::state_text(&self.machine, held, cx))
                    .into_any_element()
            }
            SkillRow::Toolbar => self.skill_toolbar(cx),
            SkillRow::Empty => self.skill_empty(cx),
            SkillRow::Group(index) => div()
                .text_step(PX_13)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(self.groups[index].clone())
                .into_any_element(),
            SkillRow::Skill { skill, first, last } => {
                let row_body = self.skill_entry(row, skill, window, cx);
                let look = *minicode_ui::theme(cx);
                return column
                    .when(first, |column| column.pt(px(GROUP_GAP)))
                    .child(
                        div()
                            .overflow_hidden()
                            .border_color(look.stroke_control)
                            .border_l_1()
                            .border_r_1()
                            .bg(look.fill_subtle)
                            .when(first, |frame| {
                                frame
                                    .border_t_1()
                                    .rounded_t(minicode_theme::RADIUS_DESKTOP.lg)
                            })
                            .when(last, |frame| {
                                frame
                                    .border_b_1()
                                    .rounded_b(minicode_theme::RADIUS_DESKTOP.lg)
                            })
                            .child(row_body),
                    )
                    .into_any_element();
            }
            SkillRow::Truncated => div()
                .child(
                    self.skills
                        .as_ref()
                        .and_then(|catalog| catalog.max_skills)
                        .map_or_else(
                            || "Skill list incomplete".into(),
                            |limit| format!("Showing the first {limit} skills found"),
                        ),
                )
                .into_any_element(),
            SkillRow::Error => div()
                .children(
                    self.error
                        .clone()
                        .map(|error| super::super::error(error, cx)),
                )
                .into_any_element(),
        };
        column.child(body).into_any_element()
    }

    fn skill_entry(
        &self,
        row: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *minicode_ui::theme(cx);
        let online = super::super::online(&self.machine, cx);
        let skill = &self.filtered[index];
        let PickerKind::File { path, .. } = &skill.kind else {
            return div().into_any_element();
        };
        let path = path.clone();
        let keyboard = path.clone();
        let selector = format!("skill-row-{}", skill.name);
        let focus = tab_stop(SharedString::from(path.clone()), window, cx);
        self.listed
            .reveal_when_focused(row, focus.is_focused(window), cx.entity_id(), cx);
        div()
            .id(SharedString::from(path.clone()))
            .debug_selector(move || selector.clone())
            .when(online, |row| {
                row.track_button(&focus)
                    .hover(|row| row.bg(look.fill_subtle))
            })
            .named(gpui::Role::Button, skill.name.clone())
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(look.stroke_separator)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_step(PX_13)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(skill.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .children(skill_harnesses(skill).into_iter().map(|harness| {
                                div()
                                    .rounded(minicode_theme::RADIUS_DESKTOP.xs)
                                    .border_1()
                                    .border_color(look.stroke_control)
                                    .px_1p5()
                                    .text_step(PX_11)
                                    .text_color(look.text_tertiary)
                                    .child(harness.to_string())
                            })),
                    ),
            )
            .when(!skill.description.is_empty(), |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!(
                            "skill-description-{}",
                            skill.name
                        )))
                        .mt(px(2.))
                        .truncate()
                        .text_step(PX_12)
                        .text_color(look.text_tertiary)
                        .tooltip(minicode_ui::tooltip::tooltip(skill.description.clone()))
                        .child(skill.description.clone()),
                )
            })
            .on_key_down(
                cx.listener(move |page, event: &gpui::KeyDownEvent, window, cx| {
                    if super::super::online(&page.machine, cx)
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        page.open_skill(keyboard.clone(), window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_click(cx.listener(move |page, _, window, cx| {
                if super::super::online(&page.machine, cx) {
                    page.open_skill(path.clone(), window, cx);
                }
            }))
            .into_any_element()
    }

    fn skill_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let online = super::super::online(&self.machine, cx);
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().text_step(PX_12).child(self.query.clone()))
            .child(
                minicode_ui::IconButton::new(
                    "refresh-settings-tools",
                    HugeIcon::RefreshCw,
                    px(14.),
                    "Rescan skills",
                )
                .disabled(!online || self.refreshing)
                .loading(self.refreshing)
                .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
            )
            .into_any_element()
    }

    fn skill_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.skills {
            Some(catalog) => self
                .list_state(
                    HugeIcon::WandSparkles,
                    if catalog.skills.is_empty() {
                        "No skills"
                    } else {
                        "No matching skills"
                    },
                    cx,
                )
                .into_any_element(),
            None if self.error.is_some() => self
                .list_state(HugeIcon::WandSparkles, "The magic wand fizzled", cx)
                .into_any_element(),
            None => div().child("Loading skills…").into_any_element(),
        }
    }
}
