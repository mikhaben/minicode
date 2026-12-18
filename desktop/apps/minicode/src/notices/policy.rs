use minicode_app_client::rules::notification_projects::known_project;
use minicode_connection::minicode_protocol::settings::{NotificationCategory, Settings};
use minicode_notifications::projects::ProjectRule;

pub fn allows(
    settings: &Settings,
    cwd: &str,
    category: NotificationCategory,
    occurred_at: i64,
    now: i64,
) -> bool {
    let Some(project) = known_project(&settings.notifications_catalog, cwd) else {
        return false;
    };
    ProjectRule::of(settings.notifications_projects.get(&project.id), category)
        .allows(occurred_at, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reminder_policy_uses_the_same_project_identity_as_its_notification_settings() {
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "notifications.catalog": [{ "id": "repo:app", "kind": "repository", "name": "App", "detail": "App", "paths": ["/work/app", "remote://build/work/app"] }],
            "notifications.projects": { "repo:app": { "disabled": ["reminders"] } }
        })).expect("project preferences");
        for path in ["/work/app/", "remote://build/work/app"] {
            assert!(!allows(
                &settings,
                path,
                NotificationCategory::Reminders,
                10,
                10
            ));
            assert!(allows(
                &settings,
                path,
                NotificationCategory::AgentInput,
                10,
                10
            ));
        }
        assert!(!allows(
            &settings,
            "/",
            NotificationCategory::Reminders,
            10,
            10
        ));
        assert!(allows(
            &settings,
            "/work/another",
            NotificationCategory::Reminders,
            10,
            10
        ));
    }
}
