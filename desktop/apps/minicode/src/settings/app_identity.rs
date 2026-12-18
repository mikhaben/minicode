use minicode_app_client::rules::machines::{
    MachineIdentityChange, device_name_problem, is_machine_icon,
};
use minicode_connection::minicode_protocol::auth::DeviceIdentity;
use serde::{Deserialize, Serialize};

use crate::device::DeviceSettings;

const KEY: &str = "minicode.appIdentity.v1";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppIdentity {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub updated_at: i64,
}

impl AppIdentity {
    pub fn load(settings: &DeviceSettings) -> Self {
        let mut value = settings
            .get(KEY)
            .and_then(|raw| serde_json::from_str::<Self>(raw).ok())
            .unwrap_or_default();
        value.name = value
            .name
            .map(|name| name.trim().to_owned())
            .filter(|name| device_name_problem(name).is_none());
        value.icon = value.icon.filter(|icon| is_machine_icon(Some(icon)));
        value
    }

    pub fn device(&self, fallback: &str) -> DeviceIdentity {
        DeviceIdentity {
            name: self.name.clone().unwrap_or_else(|| fallback.to_owned()),
            icon: self.icon.clone(),
            updated_at: self.updated_at,
        }
    }

    pub fn save(
        &self,
        change: MachineIdentityChange,
        now: i64,
        settings: &mut DeviceSettings,
    ) -> Result<Self, String> {
        let mut next = self.clone();
        if let Some(name) = change.name {
            let name = name.trim();
            if !name.is_empty()
                && let Some(problem) = device_name_problem(name)
            {
                return Err(problem);
            }
            next.name = (!name.is_empty()).then(|| name.to_owned());
        }
        if let Some(icon) = change.icon {
            if !icon.is_empty() && !is_machine_icon(Some(&icon)) {
                return Err(format!("Choose a supported machine icon, got {icon}"));
            }
            next.icon = (!icon.is_empty()).then_some(icon);
        }
        next.updated_at = now;
        settings.set(
            KEY,
            &serde_json::to_string(&next).map_err(|error| error.to_string())?,
        )?;
        Ok(next)
    }
}

pub fn follow(services: &crate::machine_services::MachineServices, cx: &mut gpui::App) {
    use minicode_connection::identity::{identity_pushes, push_device_identity};
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::rc::Rc;
    let Some(runtime) = cx.try_global::<super::runtime::SettingsRuntime>().cloned() else {
        return;
    };
    let machines = services.machines.downgrade();
    let peers = services.peers.downgrade();
    let seen = Rc::new(RefCell::new(HashSet::new()));
    let fallback = services.identity.name.clone();
    let sync = Rc::new(move |cx: &mut gpui::App| {
        let (Some(machines), Some(peers)) = (machines.upgrade(), peers.upgrade()) else {
            return;
        };
        let active = identity_pushes(&peers.read(cx).rows, machines.read(cx));
        let mut seen = seen.borrow_mut();
        seen.retain(|key| {
            active
                .iter()
                .any(|push| &(push.machine.clone(), push.device_id.clone()) == key)
        });
        let fresh = active
            .into_iter()
            .filter(|push| seen.insert((push.machine.clone(), push.device_id.clone())))
            .collect::<Vec<_>>();
        if fresh.is_empty() {
            return;
        }
        let targets = fresh
            .iter()
            .map(|push| push.machine.clone())
            .collect::<Vec<_>>();
        let identity = AppIdentity::load(&runtime.store.borrow()).device(&fallback);
        let request = push_device_identity(&machines, fresh, &identity, cx);
        cx.spawn(async move |cx| {
            let failures = request.await;
            cx.update(|cx| {
                record_delivery(&targets, failures, cx);
            });
        })
        .detach();
    });
    let arrival = sync.clone();
    cx.observe(&services.machines, move |_, cx| arrival(cx))
        .detach();
    cx.observe(&services.peers, move |_, cx| sync(cx)).detach();
}

pub fn record_delivery(
    targets: &[minicode_connection::machines::MachineId],
    failures: Vec<minicode_connection::identity::IdentityFailure>,
    cx: &mut gpui::App,
) {
    if let Some(mut runtime) = cx.try_global::<super::runtime::SettingsRuntime>().cloned() {
        runtime
            .identity_failures
            .retain(|failure| !targets.contains(&failure.machine));
        runtime.identity_failures.extend(failures);
        cx.set_global(runtime);
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::AppIdentity;
    use minicode_app_client::rules::machines::MachineIdentityChange;

    #[test]
    fn clearing_an_app_name_restores_the_host_label_and_keeps_the_icon() {
        let root = tempfile::tempdir().expect("synthetic identity");
        let mut settings = crate::device::DeviceSettings::load(root.path());
        let first = AppIdentity::default()
            .save(
                MachineIdentityChange {
                    name: Some("Desk".into()),
                    icon: Some("coffee".into()),
                },
                1,
                &mut settings,
            )
            .expect("save");
        let cleared = first
            .save(
                MachineIdentityChange {
                    name: Some(" ".into()),
                    icon: None,
                },
                2,
                &mut settings,
            )
            .expect("clear name");
        assert_eq!(cleared.device("Synthetic host").name, "Synthetic host");
        assert_eq!(cleared.icon.as_deref(), Some("coffee"));
        let loaded = AppIdentity::load(&crate::device::DeviceSettings::load(root.path()));
        assert_eq!(loaded.name, None);
        assert_eq!(loaded.updated_at, 2);
    }

    #[gpui::test]
    fn a_successful_identity_retry_only_clears_that_machines_failure(
        cx: &mut gpui::TestAppContext,
    ) {
        use minicode_connection::identity::IdentityFailure;
        use minicode_connection::machines::MachineId;
        let root = tempfile::tempdir().expect("synthetic identity delivery");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let first = MachineId("synthetic-first".into());
        let second = MachineId("synthetic-second".into());
        cx.update(|cx| {
            super::record_delivery(
                &[first.clone(), second.clone()],
                vec![
                    IdentityFailure {
                        machine: first.clone(),
                        name: "First".into(),
                        message: "Offline".into(),
                    },
                    IdentityFailure {
                        machine: second.clone(),
                        name: "Second".into(),
                        message: "Refused".into(),
                    },
                ],
                cx,
            );
            super::record_delivery(&[first], Vec::new(), cx);
            let failures = &cx
                .global::<crate::settings::runtime::SettingsRuntime>()
                .identity_failures;
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0].machine, second);
        });
    }

    #[test]
    fn a_rejected_preference_write_is_still_rejected_when_retried() {
        let root = tempfile::tempdir().expect("isolated unwritable preferences");
        let blocked = root.path().join("preferences");
        std::fs::write(&blocked, "not a directory")
            .expect("block only the synthetic preferences path");
        let mut settings = crate::device::DeviceSettings::load(&blocked);
        assert!(settings.set("synthetic-test-key", "chosen value").is_err());
        assert!(
            settings.set("synthetic-test-key", "chosen value").is_err(),
            "an in-memory value is not proof of a saved preference"
        );
    }
}
