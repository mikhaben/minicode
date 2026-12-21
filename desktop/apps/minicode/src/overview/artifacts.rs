use super::files::{Producer, Producers, producer_chip};
use super::*;
use minicode_ui::a11y::Named;
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::type_scale::TypeScaled;

pub(super) struct ArtifactRow {
    artifact: ArtifactSummary,
    meta: String,
    source: ArtifactTabSource,
    producer: Option<Producer>,
}

pub(super) fn artifact_rows(view: &SessionView) -> Vec<ArtifactRow> {
    let own = &view.key().session_id;
    let env = crate::scope::unscoped(view.row_id()).0;
    let senders = view.transcript().senders();
    let producers = Producers::of(view);
    view.artifacts()
        .iter()
        .map(|artifact| {
            let label = artifact_label(artifact.kind);
            let producer = producers.of_session(&artifact.session_id);
            let writer = (artifact.session_id != *own && producer.is_none())
                .then(|| senders.get(&artifact.session_id))
                .flatten();
            ArtifactRow {
                producer,
                meta: match writer {
                    Some(writer) => format!("{label} · {}", writer.title),
                    None => label.to_owned(),
                },
                source: ArtifactTabSource {
                    id: artifact.id.clone(),
                    title: artifact.title.clone(),
                    kind: artifact.kind,
                    env: env.clone(),
                },
                artifact: artifact.clone(),
            }
        })
        .collect()
}

impl SessionOverview {
    pub(super) fn render_artifacts(
        &self,
        rows: Vec<ArtifactRow>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = self.view.as_ref().map(Entity::downgrade);
        div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .children(rows.into_iter().map(
                |ArtifactRow {
                     artifact,
                     meta,
                     source,
                     producer,
                 }| {
                    let label = artifact_label(artifact.kind);
                    let selector = format!("overview-artifact-{}", artifact.id);
                    let hover = theme.fill_subtle;
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .named(
                            Role::Button,
                            format!("Open {} {}", label.to_lowercase(), artifact.title),
                        )
                        .flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(10.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .px(px(8.))
                        .py(px(8.))
                        .cursor_pointer()
                        .reachable(minicode_ui::focus::minicode_outline(theme))
                        .relative()
                        .group(ROW_FILL_GROUP)
                        .child(
                            row_fill()
                                .rounded(RADIUS_DESKTOP.sm)
                                .group_hover(ROW_FILL_GROUP, move |style| style.bg(hover)),
                        )
                        .on_click(cx.listener(move |overview, _: &ClickEvent, _, cx| {
                            overview.emit(SessionEvent::OpenArtifact(source.clone()), cx)
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .size(px(ARTIFACT_ICON_BOX))
                                .items_center()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .bg(theme.fill_hover)
                                .child(Icon::new(
                                    artifact_icon(artifact.kind),
                                    px(ICON),
                                    theme.text_tertiary,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .truncate()
                                        .text_step(ROW_TEXT)
                                        .line_height(px(ROW_LINE))
                                        .text_color(theme.text_secondary)
                                        .child(artifact.title.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_step(META_TEXT)
                                        .line_height(px(META_LINE))
                                        .text_color(theme.text_faint)
                                        .child(meta),
                                ),
                        )
                        .children(producer.zip(view.as_ref()).map(|(producer, view)| {
                            producer_chip(&artifact.id, producer, false, theme, view)
                        }))
                },
            ))
    }
}
