use super::*;
use gpui::{Div, ParentElement, Styled, div, px};
use minicode_app_client::rules::accounts as rules;
use minicode_ui::button::{IconButton, IconButtonSize};
use minicode_ui::icon::HugeIcon;
use minicode_ui::input::{InputLook, RevealLook, TextInput};
use minicode_ui::step_dialog::StepDialog;
use minicode_ui::type_scale::{PX_12, PX_14, TypeScaled};
use minicode_ui::{Button, theme};

const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1500);

impl AccountsPage {
    fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.copied = true;
        let generation = self.f.flow.generation;
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if page.f.flow.generation == generation {
                    page.copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn copy_button(
        &self,
        id: &'static str,
        label: &'static str,
        text: String,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> IconButton {
        IconButton::new(
            id,
            if self.copied {
                HugeIcon::Check
            } else {
                HugeIcon::Copy
            },
            px(14.),
            if self.copied { "Copied" } else { label },
        )
        .size(IconButtonSize::Large)
        .disabled(disabled)
        .on_click(cx.listener(move |page, _, _, cx| page.copy_text(text.clone(), cx)))
    }

    fn link_row(&self, url: &str, disabled: bool, cx: &mut Context<Self>) -> Div {
        let open = url.to_owned();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                Button::secondary("signin-url", "Open browser")
                    .icon(HugeIcon::ExternalLink)
                    .disabled(disabled)
                    .on_click(move |_, _, cx| cx.open_url(&open)),
            )
            .child(self.copy_button(
                "copy-signin-link",
                "Copy sign-in link",
                url.to_owned(),
                disabled,
                cx,
            ))
    }

    fn entry(&self, id: &'static str, noun: &'static str, disabled: bool, cx: &App) -> TextInput {
        let look = theme(cx);
        TextInput::new(
            id,
            self.secret.clone(),
            InputLook::dialog(look).font(minicode_ui::font::mono_family(cx)),
        )
        .secure(noun, RevealLook::minicode(look))
        .disabled(disabled)
    }

    fn status(&self, text: &'static str, waiting: bool, cx: &App) -> Div {
        let look = theme(cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(look.text_secondary)
            .when(waiting, |row| {
                row.child(minicode_ui::spinner::loader(
                    "signin-waiting",
                    px(14.),
                    look.text_tertiary,
                ))
            })
            .child(text)
    }

    pub(super) fn signin_body(
        &self,
        mut dialog: StepDialog,
        progress: &SignInProgress,
        cx: &mut Context<Self>,
    ) -> StepDialog {
        let look = *theme(cx);
        let (machine_name, icon) =
            crate::workspace::machine_states::identities::presentation(&self.machine, cx);
        dialog = dialog.child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_step(PX_12)
                .text_color(look.text_tertiary)
                .child(minicode_ui::Icon::new(
                    crate::settings::machines::icons::glyph(icon.as_deref().unwrap_or("computer")),
                    px(13.),
                    look.text_tertiary,
                ))
                .child(machine_name),
        );
        let finishing = self.f.flow.busy
            || matches!(
                progress.state,
                SignInState::Exchanging | SignInState::Adopting
            );
        let expired = progress.state == SignInState::Expired;
        let ended = rules::sign_in_ended(progress.state);
        let missing_cli = self.provider == AccountProvider::Antigravity
            && matches!(
                progress.reason.as_deref(),
                Some("harness_not_installed" | "harness_lookup_disabled")
            );
        if missing_cli {
            dialog = dialog
                .child("Antigravity CLI (agy) isn’t installed on this machine.")
                .children(crate::settings::providers::chrome::installation_guide(
                    "antigravity",
                ));
        } else if progress.flow == SignInFlow::Device {
            let code = progress.user_code.clone().unwrap_or_default();
            let copy = code.clone();
            dialog =
                dialog
                    .child(
                        div()
                            .h(px(76.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(10.))
                            .rounded(minicode_theme::RADIUS_DESKTOP.lg)
                            .border_1()
                            .border_color(look.stroke_control)
                            .bg(look.scrim)
                            .child(
                                div()
                                    .font_family(minicode_ui::font::mono_family(cx))
                                    .text_step(PX_14.em(2.))
                                    .letter_spacing(PX_14.em(2.).tracking(0.12))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(if expired { look.text_faint } else { look.text })
                                    .child(code),
                            )
                            .when(!expired, |row| {
                                row.child(self.copy_button(
                                    "copy-signin-code",
                                    "Copy code",
                                    copy,
                                    false,
                                    cx,
                                ))
                            }),
                    )
                    .child(if expired {
                        div().text_color(look.failed).child("This code expired.")
                    } else {
                        self.status(
                            if finishing {
                                "Finishing sign-in"
                            } else {
                                "Waiting for approval"
                            },
                            true,
                            cx,
                        )
                    })
                    .child(div().text_step(PX_12).text_color(look.text_tertiary).child(
                        "Signing in here can sign out this account on your other machines.",
                    ));
            if expired {
                dialog = dialog.next(Button::primary("new-device-code", "New code").on_click(
                    cx.listener(|page, _, _, cx| {
                        let account = page.f.flow.signing_account.clone();
                        page.signin(SignInFlow::Device, account, cx)
                    }),
                ));
            } else if !finishing && let Some(url) = &progress.url {
                let url = url.clone();
                dialog = dialog.next(
                    Button::primary("signin-url", "Open OpenAI page")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
        } else if progress.flow == SignInFlow::Code {
            if let Some(url) = &progress.url {
                dialog = dialog.child(self.link_row(url, finishing, cx));
            }
            dialog = dialog
                .child(
                    div()
                        .text_step(PX_12)
                        .text_color(look.text_secondary)
                        .child("Code"),
                )
                .child(self.entry("signin-code-entry", "code", finishing, cx));
            if progress.reason.as_deref() == Some("code_rejected") && !self.signin_code_edited {
                dialog = dialog.child(
                    div()
                        .text_step(PX_12)
                        .text_color(look.failed)
                        .child("Code rejected. Open the sign-in page again for a new code."),
                );
            }
            dialog = dialog.next(
                Button::primary(
                    "submit-signin-code",
                    if finishing { "Checking…" } else { "Sign in" },
                )
                .disabled(finishing || self.secret.read(cx).text().trim().is_empty())
                .on_click(cx.listener(|page, _, _, cx| page.confirm(cx))),
            );
        } else {
            dialog = dialog.child(self.status(
                if ended {
                    "Sign-in stopped"
                } else if finishing {
                    "Finishing sign-in"
                } else {
                    "Waiting for browser approval"
                },
                !ended,
                cx,
            ));
            if let Some(url) = &progress.url {
                dialog = dialog.child(self.link_row(url, finishing || ended, cx));
            }
            dialog = dialog
                .child(
                    div()
                        .text_step(PX_12)
                        .text_color(look.text_secondary)
                        .child("If the browser cannot return, paste its callback URL"),
                )
                .child(self.entry(
                    "signin-callback-entry",
                    "callback URL",
                    finishing || ended,
                    cx,
                ))
                .next(
                    Button::primary("submit-signin-callback", "Continue")
                        .disabled(
                            finishing || ended || self.secret.read(cx).text().trim().is_empty(),
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.confirm(cx))),
                );
        }
        if ended && !(progress.flow == SignInFlow::Device && expired) {
            let flow = progress.flow;
            dialog = dialog.next(Button::primary("restart-signin", "Try again").on_click(
                cx.listener(move |page, _, _, cx| {
                    let account = page.f.flow.signing_account.clone();
                    page.signin(flow, account, cx)
                }),
            ));
        }
        dialog
            .back(
                Button::ghost(
                    "cancel-signin-dialog",
                    if ended { "Close" } else { "Cancel" },
                )
                .disabled(finishing)
                .on_click(cx.listener(|page, _, _, cx| page.close_dialog(cx))),
            )
            .children(
                progress
                    .error
                    .clone()
                    .filter(|_| {
                        !missing_cli
                            && (progress.flow != SignInFlow::Code
                                || progress.reason.as_deref() != Some("code_rejected")
                                || self.signin_code_edited)
                    })
                    .map(|error| {
                        div()
                            .id("signin-error")
                            .debug_selector(|| "signin-error".into())
                            .text_color(look.failed)
                            .child(error)
                    }),
            )
    }
}
