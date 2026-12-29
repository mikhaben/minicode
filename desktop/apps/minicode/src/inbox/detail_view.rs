use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::minicode_protocol::inbox::InboxKind;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Anchor, PopoverOptions};
use minicode_ui::theme::theme;

use crate::inbox::detail::{CONTENT_WIDTH, DetailEvent, InboxDetail};
use crate::inbox::pr::PrTab;
use minicode_app_core::project_mark::{MarkPlace, project_mark};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_12, PX_18, PX_20, TypeScaled};

pub const SEND_TO_AGENT: &str = "Send to agent";
pub const ASK: &str = "Ask";
pub const CHOOSE_PROJECT: &str = "Choose project";
const PANEL_HEADER: f32 = 36.;
const PROJECT_MARK: f32 = 14.;

pub fn external_label(kind: InboxKind, gitlab: bool) -> &'static str {
    match (kind == InboxKind::Pr, gitlab) {
        (true, true) => "Review on GitLab",
        (true, false) => "Review on GitHub",
        (false, true) => "Open on GitLab",
        (false, false) => "Open on GitHub",
    }
}

impl InboxDetail {
    fn external(&self, id: &'static str, compact: bool, theme: &Theme) -> AnyElement {
        let item = &self.item;
        let label = external_label(item.kind, item.provider.as_str() == "gitlab");
        let url = item.url.trim().to_owned();
        let enabled = !url.is_empty();
        let hover = theme.fill_control;
        let hover_ink = theme.text;
        div()
            .id(id)
            .named(Role::Button, label)
            .flex()
            .flex_none()
            .h(px(if compact { 26. } else { 28. }))
            .items_center()
            .gap(px(6.))
            .rounded(RADIUS_DESKTOP.sm)
            .px(px(12.))
            .text_step(PX_12)
            .text_color(theme.text_secondary)
            .tooltip(minicode_ui::tooltip::tooltip(if enabled {
                label
            } else {
                "No link available"
            }))
            .when(!enabled, |button| button.opacity(0.4))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |button| button.bg(hover).text_color(hover_ink))
                    .reachable(minicode_outline(theme))
                    .on_click(move |_, _, cx| cx.open_url(&url))
            })
            .child(Icon::new(
                HugeIcon::ExternalLink,
                px(14.),
                theme.text_secondary,
            ))
            .child(label)
            .into_any_element()
    }

    pub fn choose_gitlab_project(&self) -> bool {
        self.item.provider.as_str() == "gitlab" && self.item.project_path.is_empty()
    }

    pub fn discuss(&mut self, cx: &mut Context<Self>) {
        cx.emit(DetailEvent::Discuss);
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        let mut item = self.item.clone();
        if self.choose_gitlab_project() {
            if self.context.projects.is_empty() || self.start_project.is_empty() {
                return;
            }
            item.project_path = self.start_project.clone();
        }
        cx.emit(DetailEvent::Start(Box::new(item)));
    }

    pub fn set_start_project(&mut self, path: String, cx: &mut Context<Self>) {
        self.start_project = path;
        self.picking_project = false;
        cx.notify();
    }

    fn outline_button(
        &self,
        id: &'static str,
        icon: Option<HugeIcon>,
        label: &'static str,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = theme.fill_subtle;
        div()
            .id(id)
            .named(Role::Button, label)
            .relative()
            .flex()
            .h(px(28.))
            .items_center()
            .gap(px(6.))
            .rounded(RADIUS_DESKTOP.sm)
            .border_1()
            .border_color(theme.stroke_strong)
            .px(px(12.))
            .text_step(PX_12)
            .text_color(theme.text_secondary)
            .cursor_pointer()
            .hover(move |button| button.bg(hover))
            .children(icon.map(|icon| Icon::new(icon, px(14.), theme.text_secondary)))
            .child(label)
    }

    fn project_picker(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let projects = &self.context.projects;
        let selected = projects
            .iter()
            .find(|project| same_project_path(&project.path, &self.start_project))
            .or_else(|| projects.first());
        let empty = projects.is_empty();
        let hover = theme.fill_control;
        let ink = theme.text;
        let menu = (self.picking_project && !empty).then(|| {
            let projects = projects.clone();
            let keys = projects
                .iter()
                .map(|project| SharedString::from(project.path.clone()))
                .collect();
            let selected = selected.map(|project| project.path.clone());
            let owner = cx.weak_entity();
            let colors = *theme;
            let rows = minicode_ui::menu::picker::PickerList::new(
                "inbox-start-project-list",
                keys,
                Some(self.project_active),
                px(30.),
                move |index, _, cx| {
                    owner
                        .update(cx, |detail, cx| {
                            let project = &projects[index];
                            let path = project.path.clone();
                            minicode_ui::menu::picker::picker_line(
                                SharedString::from(format!("inbox-start-project-{}", project.path)),
                                Role::ListBoxOption,
                                project_mark(&project.mark, px(16.), MarkPlace::Leading, cx)
                                    .unwrap_or_else(|| div().into_any_element()),
                                project.name.clone(),
                                selected.as_ref() == Some(&project.path),
                                detail.project_activity.lit(detail.project_active == index),
                                &colors,
                            )
                            .reachable(minicode_outline(&colors))
                            .on_mouse_move(cx.listener(move |detail, _, _, cx| {
                                if detail.project_activity.pointer()
                                    || detail.project_active != index
                                {
                                    detail.project_active = index;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |detail, _, _, cx| {
                                detail.set_start_project(path.clone(), cx)
                            }))
                            .into_any_element()
                        })
                        .unwrap_or_else(|_| div().into_any_element())
                },
            )
            .named(Role::ListBox, "Choose project");
            let detail = cx.entity().downgrade();
            minicode_ui::menu::picker::picker_popover(
                "inbox-start-projects",
                Anchor::Slot(self.picker_anchor.clone()),
            )
            .options(PopoverOptions {
                gap: px(4.),
                viewport_margin: px(4.),
                max_height: Some(px(256.)),
                ..PopoverOptions::default()
            })
            .on_dismiss(move |_, _, cx| {
                let _ = detail.update(cx, |detail, cx| {
                    detail.picking_project = false;
                    cx.notify();
                });
            })
            .autofocus()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(rows)
                    .capture_key_down(cx.listener(|detail, event: &gpui::KeyDownEvent, _, cx| {
                        let count = detail.context.projects.len();
                        if count == 0 {
                            return;
                        }
                        match event.keystroke.key.as_str() {
                            "down" => detail.project_active = (detail.project_active + 1) % count,
                            "up" => {
                                detail.project_active = (detail.project_active + count - 1) % count
                            }
                            "enter" => {
                                let path = detail.context.projects
                                    [detail.project_active.min(count - 1)]
                                .path
                                .clone();
                                detail.set_start_project(path, cx);
                            }
                            _ => return,
                        }
                        detail.project_activity.navigation();
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
        });
        div()
            .id("inbox-start-project")
            .named(Role::Button, CHOOSE_PROJECT)
            .relative()
            .flex()
            .h(px(28.))
            .max_w(px(192.))
            .items_center()
            .gap(px(6.))
            .rounded(RADIUS_DESKTOP.sm)
            .border_1()
            .border_color(theme.stroke_control)
            .bg(theme.fill_subtle)
            .px(px(8.))
            .text_step(PX_12)
            .text_color(theme.text_secondary)
            .child(self.picker_anchor.probe())
            .when(empty, |button| button.opacity(0.4))
            .when(!empty, |button| {
                button
                    .cursor_pointer()
                    .hover(move |button| button.bg(hover).text_color(ink))
                    .reachable(minicode_outline(theme))
                    .on_click(cx.listener(|detail, event, _, cx| {
                        detail.project_activity.from_click(event);
                        detail.project_active = detail
                            .context
                            .projects
                            .iter()
                            .position(|project| {
                                same_project_path(&project.path, &detail.start_project)
                            })
                            .unwrap_or(0);
                        detail.picking_project = !detail.picking_project;
                        cx.notify();
                    }))
            })
            .children(selected.and_then(|project| {
                project_mark(&project.mark, px(PROJECT_MARK), MarkPlace::Leading, cx)
            }))
            .child(
                div().min_w_0().truncate().child(
                    selected.map_or(CHOOSE_PROJECT.to_owned(), |project| project.name.clone()),
                ),
            )
            .child(Icon::new(
                HugeIcon::ChevronDown,
                px(12.),
                theme.text_tertiary,
            ))
            .children(menu)
            .into_any_element()
    }

    fn actions(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let panel = self.context.panel;
        let mut row: Vec<AnyElement> = Vec::new();
        if self.context.start && self.item.kind != InboxKind::Pr {
            let blocked = self.choose_gitlab_project()
                && (self.context.projects.is_empty()
                    || self.start_project.is_empty()
                    || self.details.loading
                    || self.details.error.is_some());
            let hover = theme.accent_hover;
            row.push(
                div()
                    .id("inbox-send-to-agent")
                    .named(Role::Button, SEND_TO_AGENT)
                    .flex()
                    .h(px(26.))
                    .items_center()
                    .rounded(RADIUS_DESKTOP.sm)
                    .px(px(12.))
                    .text_step(PX_12)
                    .bg(theme.accent)
                    .text_color(theme.on_accent)
                    .when(blocked, |button| button.opacity(0.4))
                    .when(!blocked, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |button| button.bg(hover))
                            .reachable(minicode_outline(theme))
                            .on_click(cx.listener(|detail, _, _, cx| detail.start(cx)))
                    })
                    .child(SEND_TO_AGENT)
                    .into_any_element(),
            );
            if self.choose_gitlab_project() {
                row.push(self.project_picker(theme, cx));
            }
        }
        row.extend(self.render_pr_actions());
        if self.context.discuss {
            row.push(
                self.outline_button("inbox-ask", Some(HugeIcon::MessageSquare), ASK, theme)
                    .reachable(minicode_outline(theme))
                    .on_click(cx.listener(|detail, _, _, cx| detail.discuss(cx)))
                    .into_any_element(),
            );
        }
        if !panel {
            row.push(self.external("inbox-open-external", false, theme));
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .pt(px(2.))
            .children(row)
            .into_any_element()
    }

    fn related(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let related = &self.context.related;
        if self.context.panel || related.is_empty() {
            return None;
        }
        let hover = theme.fill_control;
        let ink = theme.text;
        let chips =
            related
                .iter()
                .map(|session| {
                    let id = session.id.clone();
                    div()
                        .id(SharedString::from(format!("inbox-related-{}", session.id)))
                        .named(
                            Role::Button,
                            SharedString::from(format!("Open thread: {}", session.title)),
                        )
                        .tooltip(minicode_ui::tooltip::tooltip(format!(
                            "Open thread: {}",
                            session.title
                        )))
                        .flex()
                        .min_w_0()
                        .max_w(px(256.))
                        .items_center()
                        .gap(px(4.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .bg(theme.fill_subtle)
                        .px(px(8.))
                        .py(px(4.))
                        .text_step(PX_11)
                        .text_color(theme.text_secondary)
                        .cursor_pointer()
                        .hover(move |chip| chip.bg(hover).text_color(ink))
                        .reachable(minicode_outline(theme))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(DetailEvent::OpenSession(id.clone()))
                        }))
                        .child(div().truncate().child(session.title.clone()))
                        .when(session.archived, |chip| {
                            chip.child(
                                div()
                                    .flex_none()
                                    .text_color(theme.text_faint)
                                    .child("Archived"),
                            )
                        })
                })
                .collect::<Vec<_>>();
        Some(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .overflow_hidden()
                .child(
                    div()
                        .mr(px(2.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .text_step(PX_11)
                        .text_color(theme.text_tertiary)
                        .child(Icon::new(
                            HugeIcon::MessageMultiple,
                            px(14.),
                            theme.text_tertiary,
                        ))
                        .child(if related.len() == 1 {
                            "Related thread"
                        } else {
                            "Related threads"
                        }),
                )
                .children(chips)
                .into_any_element(),
        )
    }

    pub(super) fn settling(&self) -> bool {
        self.context.panel
            && (self.details.loading
                || self.thread.loading
                || self.pr.as_ref().is_some_and(|pr| pr.diff.loading))
    }

    fn scroll(&self, labels: Option<impl IntoElement>, content: AnyElement) -> AnyElement {
        let panel = self.context.panel;
        div()
            .mx_auto()
            .w_full()
            .max_w(px(CONTENT_WIDTH))
            .flex()
            .flex_col()
            .gap(px(if panel { 24. } else { 20. }))
            .px(px(if panel { 16. } else { 32. }))
            .py(px(20.))
            .children(labels)
            .child(content)
            .into_any_element()
    }

    pub(super) fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let panel = self.context.panel;
        let tabs = self.render_pr_tabs(theme, cx);
        let is_pr = tabs.is_some();
        let header = div()
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "inbox-detail",
                "Inbox detail",
            ))
            .flex()
            .flex_col()
            .gap(px(if panel { 8. } else { 10. }))
            .when(!panel, |header| header.child(self.identity(theme)))
            .child(
                div()
                    .text_step(if panel { PX_18 } else { PX_20 })
                    .line_height(px(if panel { 22.5 } else { 25. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .line_clamp(2)
                    .child(self.item.title.clone()),
            )
            .child(self.meta(theme, cx))
            .children(self.related(theme, cx))
            .child(self.actions(theme, cx));
        div()
            .flex_none()
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH))
                    .flex()
                    .flex_col()
                    .gap(px(if panel { 8. } else { 10. }))
                    .px(px(if panel { 16. } else { 32. }))
                    .pt(px(if panel { 16. } else { 20. }))
                    .when(!is_pr, |header| {
                        header.pb(px(if panel { 16. } else { 20. }))
                    })
                    .child(header)
                    .children(tabs),
            )
            .into_any_element()
    }

    fn panel_identity(&self, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .flex_none()
            .h(px(PANEL_HEADER))
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .px(px(16.))
            .pr(px(34.))
            .child(div().flex_1().min_w_0().child(self.identity(theme)))
            .child(self.external("inbox-panel-external", true, theme))
            .into_any_element()
    }
}

impl Render for InboxDetail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let panel = self.context.panel;
        let tab = self.pr_tab();
        let labels = (!self.item.labels.is_empty()).then(|| self.labels(&theme));
        let identity = panel.then(|| self.panel_identity(&theme));
        let body = match tab {
            PrTab::Code => {
                let header = self.header(&theme, cx);
                vec![header, self.render_code(labels, &theme)]
            }
            PrTab::Checks => {
                let header = self.header(&theme, cx);
                let checks = self.render_checks(&theme, cx);
                let content =
                    self.scroll(labels, checks.unwrap_or_else(|| div().into_any_element()));
                let scroll = div()
                    .id("inbox-detail-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll();
                if panel {
                    vec![scroll.child(header).child(content).into_any_element()]
                } else {
                    vec![header, scroll.child(content).into_any_element()]
                }
            }
            PrTab::Summary => {
                let header = (!panel).then(|| self.header(&theme, cx));
                let rows = div()
                    .id("inbox-detail-scroll")
                    .flex_1()
                    .min_h_0()
                    .child(self.summary_list(cx))
                    .into_any_element();
                header.into_iter().chain([rows]).collect()
            }
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .children(identity)
            .children(body)
    }
}
