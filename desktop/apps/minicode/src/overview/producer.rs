use super::*;
use gpui::WeakEntity;
use minicode_app_client::rules::agent_tree::AgentTreeRow;

use crate::scope::Scope;

const CHIP_HEIGHT: f32 = 20.;
const CHIP_ICON: f32 = 12.;

pub(super) struct Producer {
    title: String,
    opens: Option<String>,
}

pub(super) struct Producers<'a> {
    own: &'a str,
    scope: Scope,
    rows: &'a [AgentTreeRow],
}

impl<'a> Producers<'a> {
    pub(super) fn of(view: &'a SessionView) -> Self {
        Producers {
            own: &view.key().session_id,
            scope: Scope::of(view.row_id()),
            rows: &view.agents().tree,
        }
    }

    pub(super) fn of_session(&self, session_id: &str) -> Option<Producer> {
        if session_id == self.own {
            return None;
        }
        let row = self.rows.iter().find(|row| row.id == session_id)?;
        Some(Producer {
            title: row.title.clone(),
            opens: (!row.is_tombstone()).then(|| self.scope.id(&row.id)),
        })
    }
}

pub(super) fn producer_chip(
    key: &str,
    producer: Producer,
    theme: &Theme,
    view: &WeakEntity<SessionView>,
) -> AnyElement {
    let view = view.clone();
    let selector = format!("overview-producer-{key}");
    let Producer { title, opens } = producer;
    let (hover, hover_ink) = (theme.fill_strong, theme.text);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .min_w_0()
        .max_w_full()
        .items_center()
        .gap(px(4.))
        .h(px(CHIP_HEIGHT))
        .pl(px(5.))
        .pr(px(7.))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(theme.fill_control)
        .text_step(META_TEXT)
        .text_color(theme.text_secondary)
        .child(Icon::new(HugeIcon::Bot, px(CHIP_ICON), theme.text_tertiary))
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(opens.is_some(), |title| title.underline())
                .child(title.clone()),
        )
        .when_some(opens, |chip, row_id| {
            chip.named(Role::Button, format!("Open {title}"))
                .reachable(minicode_ui::focus::minicode_outline(theme))
                .cursor_pointer()
                .hover(move |style| style.bg(hover).text_color(hover_ink))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _gone = view.update(cx, |_, cx| {
                        cx.emit(SessionEvent::OpenSession(row_id.clone()))
                    });
                })
        })
        .into_any_element()
}
