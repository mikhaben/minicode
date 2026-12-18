use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use minicode_connection::minicode_protocol::remote::{SshSetupRun, SshSetupRunParams};

use crate::settings::flow_tests::{Fixture, until};

#[gpui::test]
fn an_ssh_dialog_answer_reaches_client_respond_and_finishes_setup(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let prompts = cx.read(|cx| crate::settings::runtime::prompts(cx).expect("SSH dialog entity"));
    let result = Arc::new(Mutex::new(None));
    let saved = result.clone();
    let work = cx.update(|cx| {
        let request = fixture.machine.request::<SshSetupRun>(
            SshSetupRunParams {
                job_id: "synthetic-ssh-settings".into(),
                target: "demo@synthetic-host".into(),
                port: None,
                name: Some("Synthetic remote".into()),
            },
            cx,
        );
        cx.spawn(async move |_| {
            *saved.lock().expect("SSH result") = Some(request.await);
        })
    });
    until(cx, "registered handler displays the SSH prompt", |cx| {
        !prompts.read(cx).queue.is_empty()
    });
    prompts.update(cx, |prompts, cx| {
        prompts.answer(Some("synthetic-password".into()), cx);
    });
    until(cx, "SSH setup finishes after the response", |_| {
        result.lock().expect("SSH result").is_some()
    });
    assert!(
        result
            .lock()
            .expect("SSH result")
            .as_ref()
            .expect("setup completed")
            .is_ok()
    );
    let calls = fixture.calls("client.respond");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["result"]["answer"], "synthetic-password");
    drop(work);
}

struct PromptHost(gpui::Entity<super::SshPrompts>);

#[gpui::test]
fn an_ssh_prompt_names_its_target_and_the_machine_that_requests_it(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::remote::{PromptKind, SshPromptParams};
    let fixture = Fixture::new(cx);
    let (_services, _store) = fixture.services(cx);
    let prompts = cx.read(|cx| crate::settings::runtime::prompts(cx).expect("prompts"));
    let _answer = prompts.update(cx, |prompts, cx| {
        prompts.ask(
            super::SshQuestion {
                request_id: "synthetic-names".into(),
                params: SshPromptParams {
                    job_id: "synthetic-names".into(),
                    kind: PromptKind::Password,
                    text: "Password:".into(),
                    machine_id: Some("machine-gateway".into()),
                    relay: None,
                },
            },
            jiff::Timestamp::now().as_millisecond() + 60_000,
            cx,
        )
    });
    until(cx, "SSH target resolved", |cx| {
        prompts
            .read(cx)
            .queue
            .front()
            .is_some_and(|prompt| prompt.target == "Gateway server")
    });
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        PromptHost(prompts.clone())
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    let names = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .controls()
    });
    assert!(
        names.iter().any(|control| control.role == "Dialog"
            && control.name.contains("Gateway")
            && control.name.contains("mock-local")),
        "{names:?}"
    );
}

impl gpui::Render for PromptHost {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        self.0.clone()
    }
}

#[gpui::test]
fn enter_in_the_ssh_password_field_answers_the_prompt(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let prompts = cx.read(|cx| crate::settings::runtime::prompts(cx).expect("SSH dialog entity"));
    let result = Arc::new(Mutex::new(None));
    let saved = result.clone();
    let work = cx.update(|cx| {
        let request = fixture.machine.request::<SshSetupRun>(
            SshSetupRunParams {
                job_id: "synthetic-ssh-enter".into(),
                target: "demo@synthetic-host".into(),
                port: None,
                name: Some("Synthetic remote".into()),
            },
            cx,
        );
        cx.spawn(async move |_| {
            *saved.lock().expect("SSH result") = Some(request.await);
        })
    });
    until(cx, "registered handler displays the SSH prompt", |cx| {
        !prompts.read(cx).queue.is_empty()
    });
    let shown = prompts.clone();
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        PromptHost(shown)
    });
    let field = prompts.read_with(cx, |prompts, _| {
        prompts.queue.front().expect("the prompt").field.clone()
    });
    cx.update(|window, cx| {
        field.update(cx, |field, cx| field.set_text("synthetic-enter", cx));
        window.focus(&field.focus_handle(cx), cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    until(cx, "SSH setup finishes after Enter", |_| {
        result.lock().expect("SSH result").is_some()
    });
    let calls = fixture.calls("client.respond");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["result"]["answer"], "synthetic-enter");
    drop(work);
}
