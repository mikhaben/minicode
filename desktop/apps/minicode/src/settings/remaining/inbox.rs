use crate::machine::Machine;
use crate::notifications::{
    prefs::{self, ProjectNotifications},
    settings::ProjectNotificationSettings,
};
use crate::settings::search::Reveal;
use gpui::{
    AppContext, Context, Entity, IntoElement, Render, Subscription, Task, Window, div, prelude::*,
    px,
};
use minicode_connection::minicode_protocol::{
    ForgeId,
    inbox::{InboxConfigure, InboxConfigureParams, InboxForgeParams, InboxStatus, ProviderStatus},
};
use minicode_ui::controls::{SettingsGroup, SettingsRow};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, Field, FieldEvent, FieldKind, TextInput};
use std::collections::BTreeMap;
#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;

#[derive(Default)]
struct Provider {
    status: Option<ProviderStatus>,
    busy: bool,
    error: Option<String>,
    generation: u64,
}

pub struct Inbox {
    machine: Machine,
    notifications: Entity<ProjectNotificationSettings>,
    notification_data: Entity<ProjectNotifications>,
    reveal: Reveal,
    providers: BTreeMap<&'static str, Provider>,
    url: Entity<Field>,
    token: Entity<Field>,
    work: BTreeMap<&'static str, Task<()>>,
    online: bool,
    _status: Subscription,
    _token: Subscription,
    _notifications: Subscription,
}

impl Inbox {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let store = prefs::of(cx)
            .unwrap_or_else(|| cx.new(|cx| ProjectNotifications::new(machine.clone(), cx)));
        let notification_status = cx.observe(&store, |_, _, cx| cx.notify());
        let notifications = cx.new(|cx| ProjectNotificationSettings::new(store.clone(), cx));
        let url = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("GitLab URL");
            field.set_text("https://gitlab.com", cx);
            field
        });
        let token = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("GitLab access token");
            field.set_placeholder("glpat-…", cx);
            field.set_masked(true, cx);
            field
        });
        let token_changed = cx.subscribe(&token, |page: &mut Self, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Submit {
                page.configure(false, cx);
            }
            cx.notify();
        });
        let online = super::online(&machine, cx);
        let status = cx.observe(&machine.machines, |page: &mut Self, _, cx| {
            let online = super::online(&page.machine, cx);
            let reconnect = online && !page.online;
            page.online = online;
            if reconnect {
                page.check("github", cx);
                page.check("gitlab", cx);
            }
            cx.notify();
        });
        let mut page = Self {
            machine,
            notifications,
            notification_data: store,
            reveal: Reveal::default(),
            providers: BTreeMap::from([
                ("github", Provider::default()),
                ("gitlab", Provider::default()),
            ]),
            url,
            token,
            work: BTreeMap::new(),
            online,
            _status: status,
            _token: token_changed,
            _notifications: notification_status,
        };
        page.check("github", cx);
        page.check("gitlab", cx);
        page
    }

    pub(crate) fn notification_context(
        &mut self,
        paths: Vec<String>,
        names: std::collections::HashMap<String, String>,
        looks: std::collections::HashMap<String, crate::sessions::ProjectLook>,
        scroll: gpui::ScrollHandle,
        reveal: Reveal,
        cx: &mut Context<Self>,
    ) {
        self.reveal = reveal;
        self.notifications.update(cx, |page, cx| {
            page.set_scroll(scroll);
            page.set_names(names, cx);
            page.set_looks(looks, cx);
            page.set_paths(paths, cx);
        });
        cx.notify();
    }

    fn check(&mut self, provider: &'static str, cx: &mut Context<Self>) {
        let state = self
            .providers
            .get_mut(provider)
            .expect("registered inbox provider");
        state.generation += 1;
        let generation = state.generation;
        state.busy = true;
        state.error = None;
        let request = self.machine.request::<InboxStatus>(
            InboxForgeParams {
                provider: ForgeId::new(provider),
            },
            cx,
        );
        self.work.insert(
            provider,
            cx.spawn(async move |page, cx| {
                let result = request.await;
                let _ = page.update(cx, |page, cx| {
                    let state = page
                        .providers
                        .get_mut(provider)
                        .expect("registered inbox provider");
                    if state.generation != generation {
                        return;
                    }
                    state.busy = false;
                    match result {
                        Ok(status) => {
                            if provider == "gitlab"
                                && let Some(url) = &status.url
                            {
                                page.url
                                    .update(cx, |field, cx| field.set_text(url.clone(), cx));
                            }
                            state.status = Some(status);
                        }
                        Err(error) => state.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            }),
        );
        cx.notify();
    }

    fn configure(&mut self, disconnect: bool, cx: &mut Context<Self>) {
        let token = self.token.read(cx).text().trim().to_owned();
        let state = self.providers.get_mut("gitlab").expect("GitLab");
        if state.busy || !super::online(&self.machine, cx) || !disconnect && token.is_empty() {
            return;
        }
        state.busy = true;
        state.error = None;
        state.generation += 1;
        let generation = state.generation;
        let request = self.machine.request::<InboxConfigure>(
            InboxConfigureParams {
                provider: ForgeId::new("gitlab"),
                url: Some(self.url.read(cx).text().trim().to_owned()),
                token: if disconnect { String::new() } else { token },
            },
            cx,
        );
        self.work.insert(
            "gitlab",
            cx.spawn(async move |page, cx| {
                let result = request.await;
                let _ = page.update(cx, |page, cx| {
                    let state = page.providers.get_mut("gitlab").expect("GitLab");
                    if state.generation != generation {
                        return;
                    }
                    state.busy = false;
                    match result {
                        Ok(status) => {
                            minicode_inbox::read_cache::configured(&page.machine.id.0, cx);
                            if let Some(url) = &status.url {
                                page.url
                                    .update(cx, |field, cx| field.set_text(url.clone(), cx));
                            }
                            state.status = Some(status);
                            page.token.update(cx, |field, cx| {
                                field.take(cx);
                            });
                        }
                        Err(error) => state.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            }),
        );
        cx.notify();
    }
}

impl Render for Inbox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *minicode_ui::theme(cx);
        let online = super::online(&self.machine, cx);
        let github = &self.providers["github"];
        let status = github.status.as_ref();
        let label = if github.busy {
            "Checking"
        } else if status.is_some_and(|status| status.connected) {
            "Connected"
        } else if status.is_some_and(|status| status.installed == Some(true)) {
            "Sign in required"
        } else {
            "Not installed"
        };
        let description = if status.is_some_and(|status| status.connected) {
            "GitHub CLI is installed and authenticated. Minicode uses it for GitHub inbox items."
        } else if status.is_some_and(|status| status.installed == Some(true)) {
            "Run gh auth login in a terminal, complete the sign-in flow, then check again."
        } else {
            "Install GitHub CLI from cli.github.com, run gh auth login in a terminal, then check again."
        };
        let mut controls = div()
            .flex()
            .items_center()
            .gap_2()
            .text_step(PX_12)
            .text_color(look.text_tertiary)
            .child(label);
        if !github.busy && status.is_some_and(|status| status.installed == Some(false)) {
            controls = controls.child(
                Button::secondary("install-github-cli", "Installation guide")
                    .on_click(|_, _, cx| cx.open_url("https://cli.github.com/")),
            );
        }
        controls = controls.child(
            Button::secondary(
                "check-github",
                if github.busy {
                    "Checking"
                } else {
                    "Check again"
                },
            )
            .disabled(!online || github.busy)
            .on_click(cx.listener(|page, _, _, cx| page.check("github", cx))),
        );
        let gh = SettingsGroup::new(super::look(cx))
            .title("GitHub")
            .title_mark(minicode_ui::forge_mark("github", px(16.), look.text))
            .description("Pull requests, reviews, and issues, read through the GitHub CLI.")
            .row(
                SettingsRow::new("Connection")
                    .description(description)
                    .control(controls),
            );
        let gitlab = &self.providers["gitlab"];
        let connected = gitlab
            .status
            .as_ref()
            .is_some_and(|status| status.connected);
        let input = minicode_ui::InputLook::minicode(&look);
        let mut connection = SettingsRow::new("Connection").description("Connect GitLab.com or a self-managed GitLab instance. Use a personal access token with API access; the token is stored locally and Disconnect deletes it.");
        connection = if connected {
            connection
                .control(
                    div()
                        .max_w(px(224.))
                        .truncate()
                        .text_step(PX_12)
                        .text_color(look.text_tertiary)
                        .child(self.url.read(cx).text().to_owned()),
                )
                .control(
                    Button::secondary("disconnect-gitlab", "Disconnect")
                        .disabled(gitlab.busy || !online)
                        .on_click(cx.listener(|page, _, _, cx| page.configure(true, cx))),
                )
        } else {
            connection.below(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_2()
                    .child(div().flex_1().min_w_0().child(TextInput::new(
                        "gitlab-url",
                        self.url.clone(),
                        input.clone(),
                    )))
                    .child(div().flex_1().min_w_0().child(TextInput::new(
                        "gitlab-token",
                        self.token.clone(),
                        input,
                    )))
                    .child(
                        Button::secondary(
                            "connect-gitlab",
                            if gitlab.busy { "Saving" } else { "Connect" },
                        )
                        .disabled(
                            gitlab.busy || !online || self.token.read(cx).text().trim().is_empty(),
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.configure(false, cx))),
                    ),
            )
        };
        let gl = SettingsGroup::new(super::look(cx))
            .title("GitLab")
            .title_mark(minicode_ui::forge_mark("gitlab", px(16.), look.text))
            .description("Merge requests from GitLab.com or a self-managed instance.")
            .row(connection);
        let notification_data = self.notification_data.read(cx);
        let loaded = notification_data.loaded();
        let notification_error = notification_data.error().map(str::to_owned);
        let notification_section = if loaded {
            self.notifications.clone().into_any_element()
        } else {
            div()
                .id("inbox-notifications-state")
                .debug_selector(|| "inbox-notifications-state".into())
                .role(gpui::Role::Status)
                .text_step(PX_13)
                .text_color(look.text)
                .child(crate::notifications::settings::TITLE)
                .child(div().text_step(PX_12).text_color(look.text_tertiary).child(
                    if notification_error.is_some() {
                        "Couldn’t read project notifications"
                    } else {
                        "Reading project notifications…"
                    },
                ))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(32.))
            .child(
                self.reveal
                    .control("project-notifications", notification_section, cx),
            )
            .children(notification_error.map(|error| {
                div()
                    .id("inbox-notifications-error")
                    .role(gpui::Role::Alert)
                    .child(super::error(error, cx))
            }))
            .children(
                super::state_text(
                    &self.machine,
                    loaded || status.is_some() || gitlab.status.is_some(),
                    cx,
                )
                .map(|state| div().child(state)),
            )
            .child(self.reveal.control("github", gh, cx))
            .children(github.error.clone().map(|error| super::error(error, cx)))
            .child(self.reveal.control("gitlab", gl, cx))
            .children(gitlab.error.clone().map(|error| super::error(error, cx)))
    }
}
