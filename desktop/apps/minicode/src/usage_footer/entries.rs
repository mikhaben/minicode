use super::view::compact_window_labels;
use super::*;
use gpui::{
    AnyElement, IntoElement, ParentElement, Pixels, Role, Styled, Window, div, prelude::*, px,
};
use minicode_app_client::rules::accounts as rules;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, TracksButton};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::{ActionMenu, MenuItem};
use minicode_ui::popover::{Align, Anchor, Dismiss, PopoverOptions, Side};
use minicode_ui::theme;
use minicode_ui::tooltip::tooltip;

use crate::composer::footer::{PLAIN_GAP, PLAIN_PAD_X, SHRINKS_FIRST};
use crate::composer::{mono_mark, plain_button, plain_ink};

const DETAILS_WIDTH: f32 = 300.;
const DETAILS_MAX_HEIGHT: f32 = 460.;
const DETAILS_GAP: f32 = 8.;
const ENTRY_MARK: f32 = 12.;
const ENTRY_GAP: f32 = 6.;
const ENTRY_ICON: f32 = 13.;
const REFRESH: f32 = 24.;
const REFRESH_ICON: f32 = 13.;
const RUNNING_MAX: f32 = 256.;
const RUNNING_MENU: f32 = 192.;
pub const TERMINAL: &str = "Terminal";
pub const ACCOUNT_BLOCKED_SELECTOR: &str = "footer-account-blocked";
pub(crate) const USAGE_LEAST: f32 = 2. * PLAIN_PAD_X + ENTRY_MARK + PLAIN_GAP;
pub(crate) const RUNNING_LEAST: f32 = 2. * PLAIN_PAD_X + ENTRY_ICON + PLAIN_GAP;

impl UsageFooter {
    pub(super) fn account_provider(&self) -> &'static str {
        match self.source {
            Some(UsageSource::Place { provider, .. } | UsageSource::Pool { provider, .. }) => {
                match provider {
                    AccountProvider::Claude => "claude",
                    AccountProvider::Codex => "codex",
                    AccountProvider::Opencode => "opencode",
                    AccountProvider::Antigravity => "antigravity",
                    AccountProvider::Unknown => "",
                }
            }
            Some(UsageSource::Pi {
                provider: PiUsageProvider::Anthropic,
            }) => "claude",
            Some(UsageSource::Pi {
                provider: PiUsageProvider::OpenaiCodex,
            }) => "codex",
            Some(UsageSource::OpencodeGo) => "opencode",
            _ => "",
        }
    }

    pub(super) fn block_label(&self, reason: UsageFailureReason) -> String {
        match reason {
            UsageFailureReason::SubscriptionPaused => "Subscription paused".to_owned(),
            UsageFailureReason::CreditsExhausted => "Out of credits".to_owned(),
            UsageFailureReason::NoSubscription => format!("{} not in plan", self.title()),
            UsageFailureReason::AccountRestricted => "Account restricted".to_owned(),
            _ => "Account blocked".to_owned(),
        }
    }

    pub(super) fn brand(&self) -> &'static str {
        match self.source.as_ref().and_then(source_provider) {
            Some(AccountProvider::Claude) => "Anthropic",
            Some(AccountProvider::Codex) => "OpenAI",
            Some(AccountProvider::Antigravity) => "Google",
            _ => match self.source {
                Some(UsageSource::Pi {
                    provider: PiUsageProvider::Anthropic,
                }) => "Anthropic",
                Some(UsageSource::Pi {
                    provider: PiUsageProvider::OpenaiCodex,
                }) => "OpenAI",
                Some(UsageSource::OpencodeGo) => "OpenCode",
                _ => "Usage",
            },
        }
    }

    pub(super) fn brand_mark(&self, harness: &str, side: Pixels, ink: gpui::Hsla) -> AnyElement {
        let glyph = HarnessId::new(self.glyph(harness));
        match crate::composer::brand_mark(&glyph) {
            Some(brand) => Icon::new(brand, side, ink).into_any_element(),
            None => mono_mark(&glyph, side, ink),
        }
    }

    pub(super) fn refresh_button(
        &self,
        look: &minicode_theme::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = if matches!(self.source, Some(UsageSource::Pi { .. })) {
            "Refresh Pi usage"
        } else {
            "Refresh usage"
        };
        let (ink, hover_fill, hover_ink) = (look.text_tertiary, look.fill_control, look.text);
        div()
            .id("refresh-footer-usage")
            .debug_selector(|| "refresh-footer-usage".to_owned())
            .group("refresh-footer-usage")
            .named(Role::Button, name)
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some("refresh-footer-usage".into()),
                name.into(),
            ))
            .tooltip(tooltip(if self.refreshing { "Updating" } else { name }))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(REFRESH))
            .rounded(minicode_theme::RADIUS_DESKTOP.sm)
            .when(self.refreshing, |button| {
                button.opacity(minicode_theme::OPACITY.disabled)
            })
            .when(!self.refreshing, |button| {
                button
                    .cursor_pointer()
                    .reachable(minicode_ui::focus::minicode_outline(look))
                    .hover(move |button| button.bg(hover_fill))
                    .on_click(cx.listener(|footer, _, _, cx| footer.refresh(cx)))
            })
            .child(
                Icon::new(HugeIcon::RefreshCw, px(REFRESH_ICON), ink)
                    .group_hover_color("refresh-footer-usage", hover_ink),
            )
    }

    pub fn usage_entry(
        &mut self,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let look = *theme(cx);
        let harness = self
            .session
            .as_ref()
            .map_or_else(String::new, |session| session.harness.as_str().to_owned());
        let source = self.source.as_ref()?;
        let now = jiff::Timestamp::now().as_millisecond();
        if !self.shows_usage(now) {
            return None;
        }
        let provider = source_provider(source);
        let remaining = crate::settings::accounts::show_remaining(cx);
        let blocked = match rules::login_usage(self.report.as_ref()) {
            rules::LoginUsage::Blocked { message, reason } => Some((message, reason)),
            _ => None,
        };
        let description = self
            .report
            .as_ref()
            .filter(|_| blocked.is_none())
            .map(|report| {
                report
                    .windows
                    .iter()
                    .map(|window| {
                        format!(
                            "{}: {}",
                            window.label,
                            rules::rate_limit_window_tooltip(window, now, remaining)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .or_else(|| blocked.as_ref().map(|(message, _)| message.clone()))
            .unwrap_or_default();
        let windows = (!compact).then(|| {
            let mut windows = div()
                .debug_selector(|| "footer-usage-windows".into())
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(ENTRY_GAP));
            match (&blocked, &self.report) {
                (Some((_, reason)), _) => {
                    windows = windows.child(
                        div()
                            .debug_selector(|| ACCOUNT_BLOCKED_SELECTOR.to_owned())
                            .max_w_full()
                            .truncate()
                            .text_color(look.needs)
                            .child(self.block_label(*reason)),
                    );
                }
                (None, Some(report)) if !report.windows.is_empty() => {
                    let labels = compact_window_labels(&report.windows, provider);
                    for (window, label) in report.windows.iter().zip(labels) {
                        let ink = super::tone_ink(&look, rules::usage_tone(window.used_percent));
                        windows = windows.child(
                            div()
                                .max_w_full()
                                .truncate()
                                .when_some(ink, |text, ink| text.text_color(ink))
                                .child(format!(
                                    "{} {}",
                                    label,
                                    rules::format_usage_percent(window.used_percent)
                                )),
                        );
                    }
                    if report.failure.is_some() {
                        windows = windows.child(div().text_color(look.needs).child("outdated"));
                    }
                }
                _ => windows = windows.child(self.chip_label()),
            }
            windows
        });
        let label = format!("{} usage details", self.title());
        let weak = cx.weak_entity();
        let popover = self.open.then(|| {
            minicode_ui::menu::picker::picker_popover(
                "provider-usage-details",
                Anchor::Slot(self.anchor.clone()),
            )
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::Start,
                width: Some(px(DETAILS_WIDTH)),
                max_height: Some(px(DETAILS_MAX_HEIGHT)),
                gap: px(DETAILS_GAP),
                ..Default::default()
            })
            .autofocus()
            .on_dismiss(move |reason, window, cx| {
                let _ = weak.update(cx, |footer, cx| {
                    footer.open = false;
                    if reason == Dismiss::Escape {
                        footer.button.focus(window, cx);
                    }
                    cx.notify();
                });
            })
            .child(
                minicode_ui::menu::picker::picker_card()
                    .id("provider-usage-scroll")
                    .debug_selector(|| "provider-usage-card".to_owned())
                    .max_h(px(DETAILS_MAX_HEIGHT))
                    .overflow_y_scroll()
                    .child(self.details(cx)),
            )
        });
        let ring = self.button.is_focus_visible(window).then(|| {
            minicode_ui::focus::ring(minicode_theme::RADIUS_DESKTOP.sm, px(0.), look.accent)
        });
        let least = if compact {
            2. * PLAIN_PAD_X + ENTRY_MARK
        } else {
            USAGE_LEAST
        };
        let button = plain_button("footer-provider-usage", self.open, &look)
            .flex_shrink_1()
            .min_w(px(least))
            .track_button(&self.button)
            .children(ring)
            .named(Role::Button, label.clone())
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some("footer-provider-usage".into()),
                label.clone().into(),
            ))
            .tooltip(tooltip(label))
            .when(!description.is_empty(), |button| {
                button.aria_description(description)
            })
            .on_click(cx.listener(|footer, _, _, cx| {
                footer.open = !footer.open;
                cx.notify();
            }))
            .child(self.brand_mark(&harness, px(ENTRY_MARK), plain_ink(&look)))
            .children(windows);
        Some(
            div()
                .id("footer-usage-trigger")
                .relative()
                .flex()
                .flex_shrink(SHRINKS_FIRST)
                .min_w(px(least))
                .child(self.anchor.probe())
                .child(button)
                .children(popover)
                .children(self.signin.clone())
                .into_any_element(),
        )
    }

    pub(crate) fn footer_terminal_entry(
        &mut self,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let available = self.terminal_available;
        let ring = self.terminal_button.is_focus_visible(window).then(|| {
            minicode_ui::focus::ring(minicode_theme::RADIUS_DESKTOP.sm, px(0.), look.accent)
        });
        let entry = div()
            .id("footer-terminal-controls")
            .debug_selector(|| "footer-terminal-controls".into())
            .relative()
            .flex()
            .flex_none()
            .items_center();
        if !self.terminals.is_empty() {
            let title = self
                .terminals
                .iter()
                .map(|terminal| format!("\"{}\" in {}", terminal.process, terminal.label))
                .collect::<Vec<_>>()
                .join("\n");
            let least = if compact {
                2. * PLAIN_PAD_X + ENTRY_ICON
            } else {
                RUNNING_LEAST
            };
            let button = plain_button("footer-running-terminals", self.terminal_open, &look)
                .flex_shrink_1()
                .min_w(px(least))
                .children(ring)
                .named(Role::Button, "Running terminals")
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some("footer-running-terminals".into()),
                    "Running terminals".into(),
                ))
                .tooltip(tooltip(if compact {
                    format!("Running terminals\n{title}")
                } else {
                    title
                }))
                .when(!available, |button| {
                    button.opacity(minicode_theme::OPACITY.disabled)
                })
                .when(available, |button| {
                    button
                        .track_button(&self.terminal_button)
                        .on_click(cx.listener(|footer, _, window, cx| {
                            if footer.terminal_open || footer.terminals.len() == 1 {
                                footer.terminal_menu = false;
                                if let Some(terminal) = footer.terminals.first() {
                                    (footer.dispatch)(
                                        Action::ToggleTerminal(Some(terminal.id.clone())),
                                        window,
                                        cx,
                                    );
                                }
                            } else {
                                footer.terminal_menu = !footer.terminal_menu;
                            }
                            cx.notify();
                        }))
                })
                .child(Icon::new(HugeIcon::Terminal, px(ENTRY_ICON), look.done))
                .children((!compact).then(|| {
                    div()
                        .debug_selector(|| "footer-terminal-label".into())
                        .min_w_0()
                        .max_w(px(RUNNING_MAX))
                        .truncate()
                        .child(
                            minicode_app_client::rules::terminal_tabs::running_terminal_chip_label(
                                &self.terminals,
                            ),
                        )
                }));
            let menu = (self.terminal_menu && self.terminals.len() > 1 && !self.terminal_open)
                .then(|| self.running_menu(cx));
            return entry
                .flex_shrink_1()
                .min_w(px(least))
                .child(self.terminal_anchor.probe())
                .child(button)
                .children(menu)
                .into_any_element();
        }
        let active = self.terminal_active;
        let dispatch = self.dispatch.clone();
        let hint = if active {
            TERMINAL.to_owned()
        } else {
            crate::shortcuts::with_shortcut(
                crate::terminal::dock::NEW_TERMINAL,
                "Terminal: New",
                cx,
            )
        };
        entry
            .child(
                plain_button("footer-new-terminal", self.terminal_open, &look)
                    .children(ring)
                    .named(Role::Button, hint.clone())
                    .children(minicode_ui::locator::locator(
                        cx,
                        minicode_ui::locator::Target::Press,
                        Some("footer-new-terminal".into()),
                        hint.clone().into(),
                    ))
                    .tooltip(tooltip(hint))
                    .when(!available, |button| {
                        button.opacity(minicode_theme::OPACITY.disabled)
                    })
                    .when(available, |button| {
                        button
                            .track_button(&self.terminal_button)
                            .on_click(move |_, window, cx| {
                                dispatch(
                                    if active {
                                        Action::ToggleTerminal(None)
                                    } else {
                                        Action::NewTerminal
                                    },
                                    window,
                                    cx,
                                )
                            })
                    })
                    .child(Icon::new(
                        HugeIcon::Terminal,
                        px(ENTRY_ICON),
                        if self.terminal_open {
                            look.text
                        } else {
                            plain_ink(&look)
                        },
                    ))
                    .children((!compact).then(|| {
                        div()
                            .debug_selector(|| "footer-terminal-label".into())
                            .child(TERMINAL)
                    })),
            )
            .into_any_element()
    }

    fn running_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let menu = ActionMenu::new(
            "running-terminals-menu",
            Anchor::Slot(self.terminal_anchor.clone()),
            "Running terminals",
            move |reason, window, cx| {
                let _ = weak.update(cx, |footer, cx| {
                    footer.terminal_menu = false;
                    if reason == Dismiss::Escape {
                        footer.terminal_button.focus(window, cx);
                    }
                    cx.notify();
                });
            },
        )
        .align(Align::End)
        .width(px(RUNNING_MENU));
        self.terminals
            .iter()
            .fold(menu, |menu, terminal| {
                let id = terminal.id.clone();
                let dispatch = self.dispatch.clone();
                let weak = cx.weak_entity();
                menu.entry(
                    MenuItem::new(terminal.process.clone(), move |window, cx| {
                        let _ = weak.update(cx, |footer, cx| {
                            footer.terminal_menu = false;
                            cx.notify();
                        });
                        dispatch(Action::ToggleTerminal(Some(id.clone())), window, cx);
                    })
                    .icon(HugeIcon::Terminal)
                    .hint(terminal.label.clone()),
                )
            })
            .into_any_element()
    }
}
