use gpui::{
    App, Context, Entity, IntoElement, Render, Role, SharedString, Subscription, Window, div,
    prelude::*, px, relative,
};
use minibot_native::onboarding::{Ensure, HomeOpen, home_open};
use minicode_minibot_logic::rules::home::{HomeState, home_state};
use minicode_ui::{Field, FieldKind, Icon, LucideIcon};

use crate::app::{card_ring, glass};
use crate::live::{Live, Status};
use crate::mascot;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_16, TypeScaled};

pub fn screen(
    live: &Entity<Live>,
    machine_name: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<Preparing>> {
    let live = live.read(cx);
    let profile = live.profile.as_ref()?;
    if !matches!(home_state(profile), HomeState::Preparing { .. }) {
        return None;
    }
    let name = profile.name.clone();
    let (machines, machine) = live.settings_connection()?;
    let open = home_open(
        Some((machines, machine.clone())),
        machine_name,
        matches!(live.status, Status::Open { .. }),
        window,
        cx,
    )?;
    let key = SharedString::from(format!("preparing-{}", machine.0));
    let initial_name = name.clone();
    let view = window.use_keyed_state(key, cx, move |_, cx| Preparing::new(initial_name, open, cx));
    view.update(cx, |view, _| view.name = name);
    Some(view)
}

pub struct Preparing {
    name: String,
    open: Entity<HomeOpen>,
    field: Entity<Field>,
    _changed: Subscription,
}

impl Preparing {
    fn new(name: String, open: Entity<HomeOpen>, cx: &mut Context<Self>) -> Self {
        let changed = cx.observe(&open, |_, _, cx| cx.notify());
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Message Mini");
            field.set_placeholder("Mini isn’t ready on this machine", cx);
            field.set_height_range(px(22.), px(136.), cx);
            field
        });
        Self {
            name,
            open,
            field,
            _changed: changed,
        }
    }

    fn status(&self, cx: &App) -> String {
        match self.open.read(cx).ensure() {
            Ensure::Error(_) => format!(
                "{} isn’t ready on {}",
                self.name,
                self.open.read(cx).machine_name()
            ),
            _ => format!("Getting {} ready…", self.name),
        }
    }
}

impl Render for Preparing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = minicode_ui::minibot_tokens(cx).clone();
        let open = self.open.clone();
        let failure = match self.open.read(cx).ensure() {
            Ensure::Error(message) => Some(message),
            _ => None,
        };
        div()
            .id("preparing-home")
            .debug_selector(|| "preparing-home".into())
            .size_full()
            .flex()
            .flex_col()
            .child(
                div().flex_1().flex().items_center().justify_center().child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(16.))
                        .px(px(12.))
                        .py(px(40.))
                        .child(mascot::face(mascot::shape(None), t.accent, px(84.), &t))
                        .child(
                            div()
                                .id("preparing-status")
                                .named(Role::Status, self.status(cx))
                                .max_w(px(420.))
                                .text_center()
                                .text_step(PX_16)
                                .line_height(relative(1.5))
                                .text_color(t.ink2)
                                .child(self.status(cx)),
                        ),
                ),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .mx_auto()
                    .px(px(16.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(failure.map(|message| {
                        div()
                            .id("preparing-failure")
                            .role(Role::Alert)
                            .text_color(t.attn)
                            .child(message)
                            .child(
                                minibot_native::settings::action("preparing-retry", "Retry", &t)
                                    .on_click(move |_, _, cx| {
                                        open.update(cx, |open, cx| open.retry(cx))
                                    }),
                            )
                    }))
                    .child(
                        div()
                            .relative()
                            .overflow_hidden()
                            .rounded(t.r_xl)
                            .shadow(vec![card_ring(&t)])
                            .child(glass(t.surface.opacity(0.82), t.r_xl))
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .p(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px(px(12.))
                                            .child(self.field.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("preparing-send")
                                            .debug_selector(|| "preparing-send".into())
                                            .named(Role::Button, "Send")
                                            .size(px(46.))
                                            .rounded_full()
                                            .bg(t.send)
                                            .opacity(0.45)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(Icon::new(
                                                LucideIcon::ArrowUp,
                                                px(18.),
                                                t.send_ink,
                                            )),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, Modifiers, TestAppContext};

    #[gpui::test]
    fn preparation_failure_replaces_the_status_and_retry_returns_to_pending(
        cx: &mut TestAppContext,
    ) {
        let t = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Night);
        cx.update(|cx| {
            cx.set_global(minicode_ui::FieldColors {
                placeholder: t.ink3,
                selection: t.accent,
                caret: t.ink,
            });
            cx.set_global(t);
        });
        let open = cx.new(|_| HomeOpen::new("Studio", true));
        let held = open.clone();
        let (screen, cx) = cx.add_window_view(|_, cx| Preparing::new("Pip".into(), held, cx));
        assert_eq!(
            screen.read_with(cx, |screen, cx| screen.status(cx)),
            "Getting Pip ready…"
        );
        cx.update(|_, cx| {
            open.update(cx, |open, cx| {
                open.failed("Synthetic setup refused".into(), cx)
            })
        });
        cx.run_until_parked();
        assert_eq!(
            screen.read_with(cx, |screen, cx| screen.status(cx)),
            "Pip isn’t ready on Studio"
        );
        let retry = cx.debug_bounds("preparing-retry").expect("visible retry");
        cx.simulate_click(retry.center(), Modifiers::none());
        assert_eq!(open.read_with(cx, |open, _| open.ensure()), Ensure::Pending);
        assert_eq!(
            screen.read_with(cx, |screen, cx| screen.status(cx)),
            "Getting Pip ready…"
        );
    }
}
