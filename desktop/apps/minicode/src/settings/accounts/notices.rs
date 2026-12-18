use super::*;
use gpui::{AnyElement, Div, FontWeight, Role, SharedString, div, px};
use minicode_app_client::rules::accounts::{self as rules, LoginRepair, LoginView, ProviderLogins};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::locator::{Target, locator};
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::Anchor;
use minicode_ui::type_scale::{PX_11, PX_12, TypeScaled};
use minicode_ui::{BadgeTone, HugeIcon, theme};

pub(super) fn chip(tone: BadgeTone, look: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(5.))
        .py(px(1.))
        .rounded(RADIUS_DESKTOP.xs)
        .bg(tone.fill(look))
        .text_step(PX_11)
        .font_weight(FontWeight::MEDIUM)
        .text_color(tone.ink(look))
}

struct Notice {
    key: &'static str,
    tone: BadgeTone,
    word: &'static str,
    title: String,
    message: String,
}

impl AccountsPage {
    fn notices(&self, login: &LoginView) -> Vec<Notice> {
        let failure = self
            .f
            .jobs
            .failure(self.provider, &login.id)
            .map(|failure| Notice {
                key: "failure",
                tone: if failure.warning {
                    BadgeTone::Warn
                } else {
                    BadgeTone::Bad
                },
                word: failure.word,
                title: failure.title.clone(),
                message: failure.message.clone(),
            });
        let problem = rules::login_notice(
            login.kind,
            login.status,
            login.expires_at,
            jiff::Timestamp::now().as_millisecond(),
        )
        .map(|notice| Notice {
            key: "problem",
            tone: BadgeTone::Warn,
            word: notice.badge,
            title: notice.title.into(),
            message: notice.message.into(),
        });
        failure.into_iter().chain(problem).collect()
    }

    pub(super) fn notice_badges(
        &self,
        login: &LoginView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let look = *theme(cx);
        self.notices(login)
            .into_iter()
            .map(|notice| {
                let id = SharedString::from(format!("account-{}-{}", notice.key, login.id));
                let focus = minicode_ui::focus::tab_stop(id.clone(), window, cx);
                let ring = focus
                    .is_focus_visible(window)
                    .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.xs, px(0.), look.accent));
                let name = format!("{}: {}", notice.word, notice.title);
                let opened = self.notice.as_ref().is_some_and(|(_, badge)| *badge == id);
                let account = login.id.clone();
                let badge = id.clone();
                div()
                    .relative()
                    .when(opened, |trigger| trigger.child(self.notice_anchor.probe()))
                    .child(
                        chip(notice.tone, &look)
                            .id(id.clone())
                            .debug_selector({
                                let id = id.clone();
                                move || id.to_string()
                            })
                            .named(Role::Button, name.clone())
                            .relative()
                            .children(locator(cx, Target::Press, Some(id.clone()), name.into()))
                            .track_button(&focus)
                            .children(ring)
                            .child(notice.word)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.menu = None;
                                page.add_menu = false;
                                page.notice = Some((account.clone(), badge.clone()));
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn render_notice(
        &self,
        view: &ProviderLogins,
        managed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (account, badge) = self.notice.clone()?;
        let login = view
            .logins
            .iter()
            .find(|login| login.id == account)?
            .clone();
        let notices = self.notices(&login);
        if notices.is_empty() {
            return None;
        }
        let trigger_focus = minicode_ui::focus::tab_stop(badge, window, cx);
        let weak = cx.weak_entity();
        let mut menu = ActionMenu::new(
            "account-notice",
            Anchor::Slot(self.notice_anchor.clone()),
            format!("{} status", login.display_name(self.kind().as_str())),
            move |reason, window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.notice = None;
                    if reason == minicode_ui::popover::Dismiss::Escape {
                        trigger_focus.focus(window, cx);
                    }
                    cx.notify();
                });
            },
        )
        .width(px(280.));
        for notice in &notices {
            let (title, message, tone) =
                (notice.title.clone(), notice.message.clone(), notice.tone);
            let selector = format!("account-notice-{}", notice.key);
            menu = menu.entry(MenuEntry::Content(std::rc::Rc::new(move |cx: &mut App| {
                let look = *theme(cx);
                let selector = selector.clone();
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .named(Role::Alert, format!("{title}. {message}"))
                    .px(px(10.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_step(PX_12)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tone.ink(&look))
                            .child(title.clone()),
                    )
                    .child(div().text_color(look.text_secondary).child(message.clone()))
                    .into_any_element()
            })));
        }
        if let Some(problem) = rules::login_notice(
            login.kind,
            login.status,
            login.expires_at,
            jiff::Timestamp::now().as_millisecond(),
        ) {
            let weak = cx.weak_entity();
            let id = login.id.clone();
            menu = menu.entry(match problem.repair {
                LoginRepair::SignIn => MenuItem::new("Sign in again", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        page.notice = None;
                        let flow = page.browser_flow();
                        page.signin(flow, Some(id.clone()), cx);
                    });
                })
                .icon(HugeIcon::Globe)
                .disabled(!managed || self.busy()),
                LoginRepair::ReplaceToken => MenuItem::new("Replace token", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        page.notice = None;
                        let provider = page.provider;
                        page.open_dialog(
                            Dialog::Secret {
                                provider,
                                account: Some(id.clone()),
                            },
                            cx,
                        );
                    });
                })
                .icon(HugeIcon::Key)
                .disabled(!managed || self.busy()),
            });
        }
        if self.f.jobs.failure(self.provider, &login.id).is_some() {
            let weak = cx.weak_entity();
            let id = login.id.clone();
            menu = menu.entry(
                MenuItem::new("Dismiss", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        page.notice = None;
                        page.dismiss_failure(&id, cx);
                        cx.notify();
                    });
                })
                .icon(HugeIcon::X),
            );
        }
        Some(menu.into_any_element())
    }
}
