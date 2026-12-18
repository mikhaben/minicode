use minicode_protocol::settings::{Mute, NotificationCategory, NotificationPreference};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectRule {
    pub enabled: bool,
    pub after: u64,
}

impl ProjectRule {
    pub fn of(preference: Option<&NotificationPreference>, category: NotificationCategory) -> Self {
        let Some(preference) = preference else {
            return Self {
                enabled: true,
                after: 0,
            };
        };
        let until = match preference.muted {
            Some(Mute::Until(until)) => until.saturating_sub(1),
            _ => 0,
        };
        Self {
            enabled: !matches!(preference.muted, Some(Mute::Forever | Mute::Unknown))
                && !preference.disabled.contains(&category),
            after: until.max(preference.resumed_at.unwrap_or(0)).max(
                preference
                    .enabled_after
                    .get(&category)
                    .copied()
                    .unwrap_or(0),
            ),
        }
    }
    pub fn allows(self, occurred_at: i64, now: i64) -> bool {
        self.enabled
            && i128::from(now) > i128::from(self.after)
            && i128::from(occurred_at) > i128::from(self.after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    #[test]
    fn a_scheduled_mute_allows_the_deadline_but_resume_does_not_revive_old_requests() {
        let mut preference = NotificationPreference {
            disabled: vec![],
            muted: Some(Mute::Until(200)),
            resumed_at: None,
            enabled_after: BTreeMap::new(),
        };
        let rule = ProjectRule::of(Some(&preference), NotificationCategory::Reminders);
        assert!(!rule.allows(199, 201));
        assert!(!rule.allows(200, 199));
        assert!(rule.allows(200, 200));
        preference.muted = None;
        preference.resumed_at = Some(300);
        let rule = ProjectRule::of(Some(&preference), NotificationCategory::AgentInput);
        assert!(!rule.allows(250, 301));
        assert!(rule.allows(301, 301));
    }
    #[test]
    fn category_reenable_and_forever_mute_keep_their_suppression_boundary() {
        let mut preference = NotificationPreference {
            disabled: vec![NotificationCategory::Reminders],
            muted: None,
            resumed_at: None,
            enabled_after: BTreeMap::new(),
        };
        assert!(
            !ProjectRule::of(Some(&preference), NotificationCategory::Reminders).allows(500, 500)
        );
        preference.disabled.clear();
        preference
            .enabled_after
            .insert(NotificationCategory::Reminders, 400);
        assert!(
            !ProjectRule::of(Some(&preference), NotificationCategory::Reminders).allows(400, 500)
        );
        assert!(
            ProjectRule::of(Some(&preference), NotificationCategory::Reminders).allows(401, 500)
        );
        preference.muted = Some(Mute::Forever);
        assert!(
            !ProjectRule::of(Some(&preference), NotificationCategory::Reminders).allows(501, 501)
        );
    }
}
