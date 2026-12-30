use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, Render, Task, Window, div, prelude::*,
};
use minicode_connection::minicode_protocol::ClientRequestKind;
use minicode_connection::minicode_protocol::backend::{ClientReply, ClientRespondParams};
use minicode_connection::minicode_protocol::remote::PromptKind;
use minicode_connection::minicode_protocol::remote::{SshAnswer, SshPrompt, SshPromptParams};
use minicode_connection::minicode_protocol::{ErrorCode, WireError};
use minicode_ui::input::{InputLook, RevealLook, TextInput, secret_field};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::type_scale::{PX_12, TypeScaled};
use minicode_ui::{Button, Field, FieldEvent, theme};
use tokio::sync::oneshot;

#[cfg(test)]
#[path = "ssh_prompt_flow.rs"]
mod flow_tests;

#[cfg(test)]
mod motion_tests {
    use gpui::AppContext;
    #[gpui::test]
    fn the_ssh_modal_lift_settles_and_restarts(cx: &mut gpui::TestAppContext) {
        let fixture = crate::settings::flow_tests::offline(cx);
        let prompts = cx.new(|_| super::SshPrompts::default());
        let _answer =
            prompts.update(cx, |prompts, cx| {
                prompts.ask(super::SshQuestion {
            request_id: "synthetic-motion".into(),
            params: minicode_connection::minicode_protocol::remote::SshPromptParams {
                job_id: "synthetic-motion".into(),
                kind: minicode_connection::minicode_protocol::remote::PromptKind::Password,
                text: "Password:".into(), machine_id: None, relay: None,
            },
        }, jiff::Timestamp::now().as_millisecond() + 60_000, cx)
            });
        crate::objective_editor::tests::assert_owner_lift(prompts, "ssh-prompt", 0.85, cx);
        drop(fixture);
    }
}

struct Prompt {
    question: SshQuestion,
    expires_at: i64,
    field: Entity<Field>,
    dialog_focus: minicode_ui::modal::ModalFocus,
    answer: Option<oneshot::Sender<Result<SshAnswer, WireError>>>,
    target: String,
    origin: String,
    _target: Option<Task<()>>,
    _submit: gpui::Subscription,
}

#[derive(Default)]
pub struct SshPrompts {
    queue: std::collections::VecDeque<Prompt>,
    expiry: Option<Task<()>>,
    error: Option<String>,
}

impl SshPrompts {
    pub fn has_prompt(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn cancel_job(&mut self, job_id: &str, cx: &mut Context<Self>) {
        self.queue
            .retain(|prompt| prompt.question.params.job_id != job_id);
        self.error = None;
        self.expire(cx);
        cx.notify();
    }

    pub fn ask(
        &mut self,
        question: SshQuestion,
        expires_at: i64,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<SshAnswer, WireError>> {
        let (sender, receiver) = oneshot::channel();
        let field = cx.new(secret_field);
        let focus = field.focus_handle(cx);
        let submit = cx.subscribe(
            &field,
            |prompts: &mut Self, field, event: &FieldEvent, cx| {
                let current = prompts.queue.front().is_some_and(|prompt| {
                    prompt.field == field && prompt.question.params.kind != PromptKind::HostKey
                });
                if *event == FieldEvent::Submit && current {
                    prompts.answer(Some(field.read(cx).text().to_owned()), cx);
                }
            },
        );
        self.queue.push_back(Prompt {
            target: question
                .params
                .machine_id
                .clone()
                .unwrap_or_else(|| "Connection".into()),
            origin: question
                .params
                .relay
                .as_ref()
                .map(|relay| format!("{} · {}", relay.name, relay.environment_id))
                .unwrap_or_else(|| crate::notice::THIS_COMPUTER.into()),
            question,
            expires_at,
            field,
            dialog_focus: minicode_ui::modal::ModalFocus::new(cx),
            answer: Some(sender),
            _target: None,
            _submit: submit,
        });
        self.identify_last(cx);
        cx.defer(move |cx| {
            if let Some(window) = cx.active_window() {
                let _ = window.update(cx, |_, window, cx| focus.focus(window, cx));
            }
        });
        self.expire(cx);
        cx.notify();
        receiver
    }

    fn identify_last(&mut self, cx: &mut Context<Self>) {
        use minicode_connection::minicode_client::Step;
        use minicode_connection::minicode_protocol::{backend::NoParams, remote::MachinesTopic};
        let Some(services) = cx
            .try_global::<crate::machine_services::MachineServices>()
            .cloned()
        else {
            return;
        };
        let prompt = self.queue.back_mut().expect("queued SSH prompt");
        let primary = crate::machine::Machine {
            machines: services.machines,
            id: minicode_connection::machines::MachineId::local(),
        };
        let origin = if let Some(relay) = &prompt.question.params.relay {
            let Ok(relay) = primary.bridged(&relay.environment_id, cx) else {
                return;
            };
            relay
        } else {
            let name = crate::workspace::machine_states::identities::presentation(&primary, cx).0;
            let address = match primary.status(cx) {
                Some(minicode_connection::link::MachineStatus::Open { welcome, .. }) => {
                    welcome.environment_id
                }
                _ => primary.id.0.clone(),
            };
            prompt.origin = format!("{name} · {address}");
            primary
        };
        let Some(target_id) = prompt.question.params.machine_id.clone() else {
            return;
        };
        let Ok(mut feed) = origin.subscribe::<MachinesTopic>(NoParams {}, cx) else {
            return;
        };
        let request_id = prompt.question.request_id.clone();
        prompt._target = Some(cx.spawn(async move |prompts, cx| {
            while let Some(step) = feed.next().await {
                if let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step {
                    let name = data
                        .into_iter()
                        .find(|machine| machine.id == target_id)
                        .map(|machine| machine.name);
                    let _ = prompts.update(cx, |prompts, cx| {
                        if let Some(prompt) = prompts
                            .queue
                            .iter_mut()
                            .find(|prompt| prompt.question.request_id == request_id)
                            && let Some(name) = name
                        {
                            prompt.target = name;
                            cx.notify();
                        }
                    });
                    return;
                }
            }
        }));
    }

    fn expire(&mut self, cx: &mut Context<Self>) {
        let now = jiff::Timestamp::now().as_millisecond();
        let mut alive = std::collections::VecDeque::new();
        for mut prompt in self.queue.drain(..) {
            if prompt.expires_at <= now {
                if let Some(sender) = prompt.answer.take() {
                    let _ = sender.send(Err(WireError::new(
                        ErrorCode::Timeout,
                        "SSH prompt expired",
                    )));
                }
            } else {
                alive.push_back(prompt);
            }
        }
        self.queue = alive;
        self.expiry = self
            .queue
            .iter()
            .map(|prompt| prompt.expires_at)
            .min()
            .map(|deadline| {
                cx.spawn(async move |prompts, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis((deadline - now) as u64))
                        .await;
                    let _ = prompts.update(cx, |prompts, cx| {
                        prompts.expire(cx);
                        cx.notify();
                    });
                })
            });
    }

    pub(super) fn answer(&mut self, answer: Option<String>, cx: &mut Context<Self>) {
        self.expire(cx);
        let Some(prompt) = self.queue.front() else {
            return;
        };
        let result = match answer {
            Some(answer) => {
                let result = SshAnswer { answer };
                if let Err(error) = SshPrompt::validate_result(&prompt.question.params, &result) {
                    self.error = Some(error.to_string());
                    cx.notify();
                    return;
                }
                Ok(result)
            }
            None => Err(WireError::new(ErrorCode::Cancelled, "SSH prompt cancelled")),
        };
        if let Some(mut prompt) = self.queue.pop_front() {
            prompt.field.update(cx, |field, cx| {
                field.take(cx);
            });
            if let Some(sender) = prompt.answer.take() {
                let _ = sender.send(result);
            }
        }
        self.error = None;
        self.expire(cx);
        cx.notify();
    }
}

impl Render for SshPrompts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(prompt) = self.queue.front() else {
            return div().into_any_element();
        };
        let look = *theme(cx);
        let weak = cx.weak_entity();
        let title = format!("SSH · {} · {}", prompt.target, prompt.origin);
        let mut dialog = StepDialog::new(
            "ssh-prompt",
            title,
            Vec::new(),
            0,
            DialogLook::minicode(&look, 0.85),
            Modal {
                id: "ssh-prompt".into(),
                scrim: look.scrim,
                ease: minicode_theme::MOTION.ease,
                motion: Motion::Lift,
                blur: None,
                phase: Phase::Entering,
                opening: 0,
            },
            &prompt.dialog_focus,
            move |_, cx| {
                let _ = weak.update(cx, |prompts, cx| prompts.answer(None, cx));
            },
        )
        .children(prompt.question.params.relay.as_ref().map(|relay| {
            div()
                .text_step(PX_12)
                .text_color(look.text_tertiary)
                .child(format!("Remote host request · {}", relay.environment_id))
        }))
        .child(prompt.question.params.text.clone())
        .back(
            Button::ghost("ssh-cancel", "Cancel")
                .on_click(cx.listener(|prompts, _, _, cx| prompts.answer(None, cx))),
        );
        if prompt.question.params.kind == PromptKind::HostKey {
            dialog = dialog.next(
                Button::primary("ssh-yes", "Trust host and continue").on_click(
                    cx.listener(|prompts, _, _, cx| prompts.answer(Some("yes".into()), cx)),
                ),
            );
        } else {
            let field = prompt.field.clone();
            dialog = dialog
                .child(
                    TextInput::new(
                        "ssh-answer",
                        field.clone(),
                        InputLook::dialog(&look).font(minicode_ui::font::mono_family(cx)),
                    )
                    .secure("SSH password or passphrase", RevealLook::minicode(&look)),
                )
                .next(
                    Button::primary("ssh-answer-submit", "Continue").on_click(cx.listener(
                        move |prompts, _, _, cx| {
                            prompts.answer(Some(field.read(cx).text().to_owned()), cx)
                        },
                    )),
                );
        }
        dialog
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_step(PX_12).text_color(look.failed).child(error)),
            )
            .into_any_element()
    }
}

pub struct SshQuestion {
    pub request_id: String,
    pub params: SshPromptParams,
}

impl SshQuestion {
    pub fn answer(&self, answer: String) -> Result<ClientRespondParams, String> {
        let answer = SshAnswer { answer };
        SshPrompt::validate_result(&self.params, &answer).map_err(|error| error.to_string())?;
        Ok(ClientRespondParams {
            request_id: self.request_id.clone(),
            reply: ClientReply::Result(
                serde_json::to_value(answer).map_err(|error| error.to_string())?,
            ),
        })
    }
}
