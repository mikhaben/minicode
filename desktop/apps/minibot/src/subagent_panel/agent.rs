use super::*;

impl Subagents {
    pub(super) fn agent_foot(
        &mut self,
        t: &MiniTokens,
        session_id: &str,
        cx: &mut Context<Subagents>,
    ) -> Option<gpui::Div> {
        let available = self.available(cx);
        let agent = self.agent.as_ref()?;
        let child = agent.live.read(cx).home.clone()?;
        let stops = agent.stops.clone();
        let waiting = stops.as_ref().is_some_and(|stops| stops.read(cx).waiting());
        let key = format!("cancel:{session_id}");
        let outcome = self.commands.get(&key).cloned();
        let run = child.session.busy.then(|| child.run_id.clone()).flatten();
        let this = cx.weak_entity();
        let stop = if waiting {
            let stops = stops.clone().expect("waiting background controller");
            let enabled = available && !stops.read(cx).blocked();
            let on_stop: OnStop =
                Box::new(move |_, cx| stops.update(cx, |stops, cx| stops.ask(cx)));
            Some((enabled, on_stop))
        } else {
            run.map(|run_id| {
                let enabled = available && !outcome.as_ref().is_some_and(Outcome::holds);
                let params = SessionCancelParams {
                    session_id: session_id.to_owned(),
                    run_id: Some(run_id),
                    agents: None,
                    app: None,
                };
                let stopper = this.clone();
                let key = key.clone();
                let on_stop: OnStop = Box::new(move |_, cx| {
                    let key = key.clone();
                    let params = params.clone();
                    let _gone = stopper.update(cx, |subagents, cx| {
                        subagents.command::<SessionsCancel>(key, params, cx)
                    });
                });
                (enabled, on_stop)
            })
        };
        let effort = child
            .session
            .model_settings
            .iter()
            .find(|(id, _)| is_effort_setting_id(id))
            .map(|(_, value)| value.clone());
        let retry_key = key.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .items_start()
                .gap(px(8.))
                .pt(px(8.))
                .px(px(16.))
                .pb(px(16.))
                .children(stops)
                .children(operation(
                    t,
                    "subagent-cancel-retry",
                    outcome.as_ref(),
                    t.attn,
                    move |_, cx| {
                        let key = retry_key.clone();
                        let _gone = this.update(cx, |subagents, cx| {
                            subagents.retry::<SessionsCancel>(key, cx)
                        });
                    },
                ))
                .child(runtime_pill(
                    t,
                    child.session.harness.as_str(),
                    Some(child.session.model.as_str()),
                    effort.as_deref(),
                    stop,
                )),
        )
    }
}
