use gpui::{Context, Entity};
use jiff::tz::TimeZone;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Topic;
use minicode_connection::minicode_protocol::automations::AutomationsTopic;
use minicode_connection::minicode_protocol::minibot::{
    MinibotHome, MinibotProfile, MinibotProfileTopic,
};
use minicode_connection::minicode_protocol::sessions::{
    SessionSync, SessionTopic, SessionTopicParams,
};
use minicode_minibot_logic::rules::routines::NewRoutine;
use minicode_platform::date::SystemDateText;

use super::Routines;

impl Routines {
    pub fn connected(
        machines: Entity<Machines>,
        machine: MachineId,
        machine_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut routines = Self::new(
            machine_name,
            Box::new(SystemDateText::new(None)),
            TimeZone::system(),
        );
        routines.sink = Some((machines, machine));
        routines.watch::<MinibotProfileTopic, _>(
            Default::default(),
            |this, profile, cx| this.set_profile(profile, cx),
            cx,
        );
        routines.watch::<AutomationsTopic, _>(
            Default::default(),
            |this, rows, cx| this.set_routines(rows, cx),
            cx,
        );
        routines
    }

    fn watch<T: Topic<Snapshot = V, Event = V>, V: 'static>(
        &mut self,
        params: T::Params,
        receive: impl Fn(&mut Self, V, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((machines, machine)) = &self.sink else {
            return;
        };
        let mut subscription = match machines.read(cx).subscribe::<T>(machine, params) {
            Ok(subscription) => subscription,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        self.feeds.push(cx.spawn(async move |this, cx| {
            while let Some(step) = subscription.next().await {
                let gone = this.update(cx, |this, cx| {
                    match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            this.error = None;
                            receive(this, data, cx);
                        }
                        Ok(Step::End { reason, .. }) => {
                            this.error = Some(format!("{} ended: {reason:?}", T::NAME));
                        }
                        Err(error) => this.error = Some(error.to_string()),
                        _ => {}
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    break;
                }
            }
        }));
    }

    pub fn set_profile(&mut self, profile: MinibotProfile, cx: &mut Context<Self>) {
        let moved =
            self.profile.as_ref().and_then(|known| known.home.as_ref()) != profile.home.as_ref();
        if moved {
            self.agent = None;
            self.agent_feed = None;
            if let Some(home) = &profile.home {
                self.follow_agent(home.clone(), cx);
            }
        }
        self.profile = Some(profile);
        cx.notify();
    }

    fn follow_agent(&mut self, home: MinibotHome, cx: &mut Context<Self>) {
        let Some((machines, machine)) = &self.sink else {
            return;
        };
        let params = SessionTopicParams {
            session_id: home.session_id.clone(),
            view: Default::default(),
            app: None,
            window: None,
        };
        let mut subscription = match machines.read(cx).subscribe::<SessionTopic>(machine, params) {
            Ok(subscription) => subscription,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        self.agent_feed = Some(cx.spawn(async move |this, cx| {
            while let Some(step) = subscription.next().await {
                let value = match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => match data {
                        SessionSync::Snapshot { value, .. } | SessionSync::Delta { value, .. } => {
                            value
                        }
                        _ => continue,
                    },
                    _ => continue,
                };
                let session = &value.session;
                let agent = NewRoutine {
                    home_session_id: home.session_id.clone(),
                    home_cwd: home.cwd.clone(),
                    harness: session.harness,
                    model: session.model.clone(),
                    model_settings: session.model_settings.clone(),
                };
                if this
                    .update(cx, |this, cx| this.set_agent(agent, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}
