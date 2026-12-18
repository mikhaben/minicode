use super::*;
use gpui::{App, div};
use minicode_ui::controls::{SettingsGroup, SettingsRow, Toggle, ToggleLook};

const REMAINING_KEY: &str = "monocode.showRemainingUsage";

pub(crate) fn remaining(cx: &App) -> bool {
    cx.try_global::<crate::settings::runtime::SettingsRuntime>()
        .is_some_and(|runtime| runtime.store.borrow().get(REMAINING_KEY) == Some("true"))
}

pub struct AccountsOverview {
    pub(super) pages: Vec<Entity<AccountsPage>>,
    pub(super) rotation_open: std::collections::HashMap<String, bool>,
    pub(in crate::settings) reveal: crate::settings::search::Reveal,
    error: Option<String>,
}

impl AccountsOverview {
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for page in &self.pages {
            page.update(cx, |page, cx| page.refresh(cx));
        }
    }

    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let pages: Vec<_> = minicode_app_client::accounts::POOL_PROVIDERS
            .into_iter()
            .map(|provider| cx.new(|cx| AccountsPage::new(machine.clone(), provider, cx)))
            .collect();
        for page in &pages {
            cx.observe(page, |_, _, cx| cx.notify()).detach();
        }
        Self {
            pages,
            rotation_open: Default::default(),
            reveal: Default::default(),
            error: None,
        }
    }
}

impl Render for AccountsOverview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *minicode_ui::theme(cx);
        let weak = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .gap(gpui::px(14.))
            .text_color(look.text)
            .children(self.pages.first().and_then(|page| {
                page.read(cx).manage_card(page.downgrade(), cx)
            }))
            .children(self.render_rotation(cx))
            .child(
                self.reveal.control(
                    "provider-accounts",
                    div()
                        .flex()
                        .flex_col()
                        .gap(gpui::px(14.))
                        .mt(gpui::px(-6.))
                        .children(self.pages.iter().cloned()),
                    cx,
                ),
            )
            .child(
                div().pt(gpui::px(32.)).child(
                    SettingsGroup::new(crate::settings::remaining::look(cx))
                        .title("Usage")
                        .row(
                            self.reveal.row(
                                "show-remaining-usage",
                                SettingsRow::new("Show remaining usage"),
                                Toggle::new(
                                    "remaining-usage",
                                    "Show remaining usage",
                                    remaining(cx),
                                    ToggleLook::minicode(&look),
                                )
                                .on_change(crate::settings::with_switch_sound(move |value, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        if let Some(runtime) = cx
                                            .try_global::<crate::settings::runtime::SettingsRuntime>()
                                        {
                                            this.error = runtime
                                                .store
                                                .borrow_mut()
                                                .set(
                                                    REMAINING_KEY,
                                                    if value { "true" } else { "false" },
                                                )
                                                .err()
                                                .map(String::from);
                                            for page in &this.pages {
                                                page.update(cx, |_, cx| cx.notify());
                                            }
                                        }
                                        cx.notify();
                                    });
                                })),
                                cx,
                            ),
                        ),
                ),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_color(look.failed).child(error)),
            )
    }
}
