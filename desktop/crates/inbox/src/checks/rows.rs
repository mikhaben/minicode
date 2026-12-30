use gpui::Role;
use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox_checks::{
    Counts, describe_counts, duration, evidence_path, evidence_url, excerpt, is_commit,
    is_http_url, state_label,
};
use minicode_connection::minicode_protocol::inbox::{CheckState, GithubAnnotation, GithubCheck};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};

use super::{ANNOTATION_LIMIT, PrChecks, mark};
use minicode_source_control::changes::spinner;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_14, TypeScaled};

impl PrChecks {
    fn render_annotation(
        &self,
        annotation: &GithubAnnotation,
        theme: &Theme,
        cx: &App,
    ) -> AnyElement {
        let head = self
            .checks
            .as_ref()
            .map(|checks| checks.head_oid.as_str())
            .unwrap_or_default();
        let relative = evidence_path(&annotation.path);
        let readable =
            !self.cwd.is_empty() && relative.is_some() && is_commit(head) && annotation.line > 0;
        let source = relative
            .as_ref()
            .and_then(|relative| self.sources.get(&format!("{head}\u{0}{relative}")))
            .cloned()
            .flatten();
        let (first, lines) = source
            .as_ref()
            .and_then(|text| text.as_deref())
            .map_or((1, Vec::new()), |text| excerpt(text, annotation.line));
        let url = evidence_url(&self.repo, &annotation.path, head, annotation.line);
        let location = if annotation.line > 0 {
            format!("{}:{}", annotation.path, annotation.line)
        } else {
            annotation.path.clone()
        };
        let mut message = annotation
            .message
            .split('\n')
            .map(|line| line.trim_end_matches('\r'));
        let title = message.next().unwrap_or_default().to_owned();
        let rest = message.collect::<Vec<_>>().join("\n");
        let failure = annotation.level == "failure";
        let hover = theme.fill_subtle;
        let ink = theme.text;
        div()
            .min_w_0()
            .overflow_hidden()
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(theme.stroke_separator)
            .when(!annotation.path.is_empty(), |card| {
                card.child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .border_b_1()
                        .border_color(theme.stroke_separator)
                        .bg(theme.fill_subtle)
                        .px(px(12.))
                        .py(px(8.))
                        .text_step(PX_12)
                        .text_color(theme.text_tertiary)
                        .child(minicode_ui::file_icon::file_type_icon(
                            &annotation.path,
                            px(13.),
                        ))
                        .child(div().flex_1().min_w_0().truncate().child(location.clone()))
                        .children(url.map(|url| {
                            div()
                                .id(SharedString::from(format!("evidence-{location}")))
                                .named(
                                    Role::Button,
                                    SharedString::from(format!("View {location} on GitHub")),
                                )
                                .flex()
                                .flex_none()
                                .size(px(24.))
                                .items_center()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.xs)
                                .cursor_pointer()
                                .tooltip(minicode_ui::tooltip::tooltip(
                                    "View source at the checked commit",
                                ))
                                .reachable(minicode_outline(theme))
                                .hover(move |button| button.bg(hover).text_color(ink))
                                .on_click(move |_, _, cx| cx.open_url(&url))
                                .child(Icon::new(HugeIcon::ExternalLink, px(12.), theme.text_faint))
                        })),
                )
            })
            .when(!lines.is_empty(), |card| {
                card.child(
                    div()
                        .py(px(8.))
                        .font_family(mono_family(cx))
                        .text_step(PX_11)
                        .line_height(px(20.))
                        .children(lines.iter().enumerate().map(|(index, line)| {
                            let number = first + index;
                            let hit =
                                i64::try_from(number).is_ok_and(|number| number == annotation.line);
                            div()
                                .flex()
                                .gap(px(16.))
                                .border_l_2()
                                .pr(px(12.))
                                .map(|row| {
                                    if hit {
                                        row.border_color(theme.failed.opacity(0.4))
                                            .bg(theme.failed_soft)
                                            .text_color(theme.text_secondary)
                                    } else {
                                        row.border_color(gpui::transparent_black())
                                            .text_color(theme.text_tertiary)
                                    }
                                })
                                .child(
                                    div()
                                        .w(px(32.))
                                        .flex_none()
                                        .text_right()
                                        .text_color(theme.text_faint)
                                        .child(number.to_string()),
                                )
                                .child(div().whitespace_nowrap().child(if line.is_empty() {
                                    " ".to_owned()
                                } else {
                                    line.clone()
                                }))
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_start()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(12.))
                    .when(!lines.is_empty(), |row| {
                        row.border_t_1().border_color(theme.stroke_separator)
                    })
                    .child(div().mt(px(2.)).child(Icon::new(
                        if failure {
                            HugeIcon::CircleX
                        } else {
                            HugeIcon::AlertCircle
                        },
                        px(12.),
                        if failure {
                            theme.failed.opacity(0.7)
                        } else {
                            theme.needs.opacity(0.7)
                        },
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_step(PX_12)
                                    .text_color(theme.text_secondary)
                                    .child(title),
                            )
                            .when(!rest.is_empty(), |body| {
                                body.child(
                                    div()
                                        .mt(px(6.))
                                        .font_family(mono_family(cx))
                                        .text_step(PX_11)
                                        .text_color(theme.text_tertiary)
                                        .child(rest),
                                )
                            })
                            .when(readable && source.is_some() && lines.is_empty(), |body| {
                                body.child(
                                    div()
                                        .mt(px(8.))
                                        .text_step(PX_10)
                                        .text_color(theme.text_faint)
                                        .child("Source preview unavailable for this commit."),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_details(
        &self,
        key: &str,
        check: &GithubCheck,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.rows.get(key);
        let details = row.and_then(|row| row.details.as_ref());
        let mut body: Vec<AnyElement> = Vec::new();
        if row.is_some_and(|row| row.loading) && details.is_none() {
            body.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(4.))
                    .text_color(theme.text_tertiary)
                    .child(spinner(
                        SharedString::from(format!("steps-{key}")),
                        16.,
                        theme.text_tertiary,
                    ))
                    .child("Loading steps…")
                    .into_any_element(),
            );
        }
        if let Some(error) = row.and_then(|row| row.error.clone()) {
            let retry_key = key.to_owned();
            let retry_check = check.clone();
            let hover = theme.fill_subtle;
            body.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_color(theme.text_tertiary)
                    .child("Could not load job details.")
                    .child(div().text_step(PX_11).child(error))
                    .child(
                        div()
                            .id(SharedString::from(format!("retry-{key}")))
                            .named(Role::Button, "Retry details")
                            .rounded(RADIUS_DESKTOP.xs)
                            .px(px(8.))
                            .reachable(minicode_outline(theme))
                            .py(px(4.))
                            .cursor_pointer()
                            .hover(move |button| button.bg(hover))
                            .on_click(cx.listener(move |checks, _, _, cx| {
                                checks.read_details(retry_key.clone(), &retry_check, cx)
                            }))
                            .child("Retry details"),
                    )
                    .into_any_element(),
            );
        }
        if let Some(details) = details {
            let all = row.is_some_and(|row| row.all_annotations);
            let shown = if all {
                details.annotations.len()
            } else {
                ANNOTATION_LIMIT.min(details.annotations.len())
            };
            for annotation in &details.annotations[..shown] {
                body.push(self.render_annotation(annotation, theme, cx));
            }
            if !all && details.annotations.len() > ANNOTATION_LIMIT {
                let more = key.to_owned();
                let hover = theme.fill_subtle;
                let ink = theme.text;
                body.push(
                    div()
                        .id(SharedString::from(format!("annotations-{key}")))
                        .named(
                            Role::Button,
                            SharedString::from(format!(
                                "Show {} more annotations",
                                details.annotations.len() - ANNOTATION_LIMIT
                            )),
                        )
                        .rounded(RADIUS_DESKTOP.xs)
                        .px(px(8.))
                        .py(px(4.))
                        .text_step(PX_11)
                        .text_color(theme.text_tertiary)
                        .cursor_pointer()
                        .reachable(minicode_outline(theme))
                        .hover(move |button| button.bg(hover).text_color(ink))
                        .on_click(cx.listener(move |checks, _, _, cx| {
                            checks.rows.entry(more.clone()).or_default().all_annotations = true;
                            cx.notify();
                        }))
                        .child(format!(
                            "Show {} more annotations",
                            details.annotations.len() - ANNOTATION_LIMIT
                        ))
                        .into_any_element(),
                );
            }
            if details.steps.is_empty() {
                body.push(
                    div()
                        .text_color(theme.text_tertiary)
                        .child("No steps reported for this job.")
                        .into_any_element(),
                );
            } else {
                let open = row.is_some_and(|row| row.steps_open);
                let steps_key = key.to_owned();
                let hover = theme.text;
                let counts =
                    describe_counts(Counts::of(details.steps.iter().map(|step| step.state)));
                body.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .id(SharedString::from(format!("steps-toggle-{key}")))
                                .named(Role::Button, "View run steps")
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_step(PX_11)
                                .text_color(theme.text_tertiary)
                                .cursor_pointer()
                                .reachable(minicode_outline(theme))
                                .hover(move |summary| summary.text_color(hover))
                                .on_click(cx.listener(move |checks, _, _, cx| {
                                    let row = checks.rows.entry(steps_key.clone()).or_default();
                                    row.steps_open = !row.steps_open;
                                    cx.notify();
                                }))
                                .child(Icon::new(
                                    if open {
                                        HugeIcon::ChevronDown
                                    } else {
                                        HugeIcon::ChevronRight
                                    },
                                    px(12.),
                                    theme.text_tertiary,
                                ))
                                .child("View run steps")
                                .child(
                                    div()
                                        .ml_auto()
                                        .pl(px(8.))
                                        .text_step(PX_10)
                                        .text_color(theme.text_faint)
                                        .children(counts),
                                ),
                        )
                        .when(open, |steps| {
                            steps.children(details.steps.iter().map(|step| {
                                let (icon, ink) = mark(step.state, theme);
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .rounded(RADIUS_DESKTOP.xs)
                                    .px(px(8.))
                                    .py(px(4.))
                                    .when(step.state == CheckState::Fail, |row| {
                                        row.bg(theme.failed_soft)
                                    })
                                    .child(Icon::new(icon, px(16.), ink))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_color(theme.text_secondary)
                                            .child(step.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(theme.text_tertiary)
                                            .font_features(minicode_ui::text::tabular_nums())
                                            .children(duration(
                                                step.started_at.as_deref(),
                                                step.completed_at.as_deref(),
                                            )),
                                    )
                            }))
                        })
                        .into_any_element(),
                );
            }
            if check.state == CheckState::Fail
                && details.annotations.is_empty()
                && details.notice.is_none()
            {
                body.push(
                    div()
                        .mt(px(12.))
                        .text_color(theme.text_tertiary)
                        .child("No error annotations reported. View the full log on GitHub.")
                        .into_any_element(),
                );
            }
            if let Some(notice) = &details.notice {
                body.push(
                    div()
                        .mt(px(12.))
                        .text_color(theme.text_tertiary)
                        .child(notice.clone())
                        .into_any_element(),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(12.))
            .py(px(12.))
            .pl(px(40.))
            .pr(px(12.))
            .text_step(PX_12)
            .children(body)
            .into_any_element()
    }

    pub(super) fn render_row(
        &self,
        key: String,
        check: GithubCheck,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.is_expanded(&key, &check);
        let expandable = self.expandable(&check);
        let (icon, ink) = mark(check.state, theme);
        let status = state_label(check.state);
        let took = duration(check.started_at.as_deref(), check.completed_at.as_deref());
        let workflow = check.workflow.trim().to_owned();
        let details = self.rows.get(&key).and_then(|row| row.details.as_ref());
        let failed_step = details
            .map(|details| {
                details
                    .steps
                    .iter()
                    .filter(|step| step.state == CheckState::Fail)
                    .map(|step| step.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|steps| !steps.is_empty());
        let failure = details.and_then(|details| {
            details
                .annotations
                .iter()
                .find(|annotation| annotation.level == "failure")
                .and_then(|annotation| {
                    annotation
                        .message
                        .split('\n')
                        .map(|line| line.trim_end_matches('\r'))
                        .find(|line| !line.trim().is_empty())
                        .map(str::to_owned)
                })
        });
        let subtitle = failure
            .clone()
            .or_else(|| failed_step.as_ref().map(|step| format!("Failed at {step}")));
        let url = check.url.clone().filter(|url| is_http_url(Some(url)));
        let hover = theme.fill_subtle;
        let toggle_key = key.clone();
        let toggle_check = check.clone();
        let chevron_key = key.clone();
        let chevron_check = check.clone();
        let open_url = url.clone();
        let row_name = SharedString::from(if expandable {
            format!("{} details", check.name)
        } else {
            check.name.clone()
        });
        let main = div()
            .id(SharedString::from(format!("check-{key}")))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(10.))
            .rounded(RADIUS_DESKTOP.sm)
            .when(expandable || url.is_some(), |row| {
                row.cursor_pointer()
                    .reachable(minicode_outline(theme))
                    .named(Role::Button, row_name.clone())
            })
            .on_click(cx.listener(move |checks, _, _, cx| {
                if expandable {
                    checks.toggle(toggle_key.clone(), &toggle_check, cx);
                } else if let Some(url) = &open_url {
                    cx.open_url(url);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(20.))
                    .h(px(28.))
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon, px(16.), ink)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(10.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_step(
                                        PX_14.with_leading(minicode_ui::type_scale::LEADING_SNUG),
                                    )
                                    .letter_spacing(px(-0.15))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(check.name.clone()),
                            )
                            .when(!workflow.is_empty(), |row| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_step(PX_11)
                                        .text_color(theme.text_faint)
                                        .child(workflow.clone()),
                                )
                            }),
                    )
                    .children(subtitle.map(|subtitle| {
                        div()
                            .mt(px(2.))
                            .min_w_0()
                            .truncate()
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child(subtitle)
                    })),
            );
        let status_ink = ink;
        div()
            .min_w_0()
            .rounded(RADIUS_DESKTOP.lg)
            .when(expanded, |row| row.bg(theme.fill_subtle))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .rounded(RADIUS_DESKTOP.lg)
                    .px(px(8.))
                    .py(px(8.))
                    .hover(move |row| row.bg(hover))
                    .child(main)
                    .child(
                        div()
                            .w(px(56.))
                            .flex_none()
                            .text_step(PX_11)
                            .text_color(status_ink)
                            .child(status),
                    )
                    .child(
                        div()
                            .w(px(44.))
                            .mr(px(4.))
                            .flex_none()
                            .text_right()
                            .whitespace_nowrap()
                            .text_step(PX_10)
                            .font_features(minicode_ui::text::tabular_nums())
                            .text_color(theme.text_faint)
                            .children(took),
                    )
                    .child(if expandable {
                        div()
                            .id(SharedString::from(format!("check-chevron-{key}")))
                            .flex()
                            .flex_none()
                            .size(px(28.))
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS_DESKTOP.md)
                            .cursor_pointer()
                            .hover(move |button| button.bg(hover))
                            .on_click(cx.listener(move |checks, _, _, cx| {
                                checks.toggle(chevron_key.clone(), &chevron_check, cx)
                            }))
                            .child(Icon::new(
                                if expanded {
                                    HugeIcon::ChevronDown
                                } else {
                                    HugeIcon::ChevronRight
                                },
                                px(12.),
                                theme.text_faint,
                            ))
                            .into_any_element()
                    } else {
                        div().size(px(28.)).flex_none().into_any_element()
                    })
                    .child(match url {
                        Some(url) => div()
                            .id(SharedString::from(format!("check-open-{key}")))
                            .named(Role::Button, "View full log on GitHub")
                            .flex()
                            .flex_none()
                            .size(px(24.))
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS_DESKTOP.sm)
                            .opacity(0.6)
                            .cursor_pointer()
                            .tooltip(minicode_ui::tooltip::tooltip("View full log on GitHub"))
                            .reachable(minicode_outline(theme))
                            .hover(move |button| button.opacity(1.).bg(theme.fill_control))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(Icon::new(
                                HugeIcon::ExternalLink,
                                px(12.),
                                theme.text_tertiary,
                            ))
                            .into_any_element(),
                        None => div().size(px(24.)).flex_none().into_any_element(),
                    }),
            )
            .when(expanded, |row| {
                row.child(self.render_details(&key, &check, theme, cx))
            })
            .into_any_element()
    }
}
