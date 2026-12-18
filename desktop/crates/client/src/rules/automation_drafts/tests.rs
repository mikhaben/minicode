use jiff::civil::{Date, DateTime, Time, date};
use jiff::tz::{Offset, TimeZone};

use super::*;
use crate::rules::automation_templates::{AUTOMATION_TEMPLATES, TemplateCategory, templates_for};

struct Plain;

impl DateText for Plain {
    fn date(&self, day: Date, _: bool) -> String {
        format!("{}/{}", day.month(), day.day())
    }
    fn weekday(&self, day: Date, _: bool) -> String {
        format!("{:?}", day.weekday())[..3].to_owned()
    }
    fn clock(&self, time: Time, _: ClockFormat) -> String {
        format!("{:02}:{:02}", time.hour(), time.minute())
    }
    fn date_time(&self, at: DateTime) -> String {
        at.to_string()
    }
}

fn ms(at: DateTime) -> i64 {
    TimeZone::UTC
        .to_ambiguous_zoned(at)
        .compatible()
        .expect("a UTC instant")
        .timestamp()
        .as_millisecond()
}

fn draft() -> AutomationUpsert {
    new_automation_draft(
        "a1".into(),
        "/work/app".into(),
        HarnessId::new("claude"),
        "claude:sonnet".into(),
    )
}

#[test]
fn s33_ac1_a_new_draft_runs_in_the_project_folder_with_full_access() {
    let draft = draft();
    assert_eq!(draft.workspace_mode, AutomationWorkspaceMode::Current);
    assert_eq!(
        draft.runtime_mode,
        minicode_protocol::sessions::RuntimeMode::FullAccess
    );
    assert_eq!(draft.missed_run_grace_minutes, 720);
    assert!(draft.enabled && draft.fallback_models.is_none() && draft.triggers.is_empty());
    assert_eq!((draft.time.as_str(), draft.day_of_week), ("09:00", 1));
}

#[test]
fn a_template_draft_carries_its_name_prompt_and_one_trigger_as_the_primary_schedule() {
    let bugs = &AUTOMATION_TEMPLATES[0];
    let ids = || DraftIds {
        automation: "a1".into(),
        trigger: "t1".into(),
    };
    let made = draft_from_template(
        ids(),
        "/work/app".into(),
        HarnessId::new("claude"),
        "m".into(),
        bugs,
    );
    assert_eq!(
        (made.name.as_str(), made.prompt.as_str()),
        (bugs.name, bugs.prompt)
    );
    assert_eq!(made.triggers.len(), 1);
    assert_eq!(made.schedule_kind, AutomationScheduleKind::Weekdays);
    assert_eq!(made.time, "09:00");
    let scan = templates_for(TemplateCategory::Security)[0];
    let weekly = draft_from_template(
        ids(),
        "/w".into(),
        HarnessId::new("claude"),
        "m".into(),
        scan,
    );
    assert_eq!(
        (
            weekly.schedule_kind,
            weekly.time.as_str(),
            weekly.day_of_week
        ),
        (AutomationScheduleKind::Weekly, "10:00", 1)
    );
    let review = AUTOMATION_TEMPLATES
        .iter()
        .find(|template| template.id == "review-pull-requests")
        .expect("the pull request example");
    let forge = draft_from_template(
        ids(),
        "/w".into(),
        HarnessId::new("claude"),
        "m".into(),
        review,
    );
    assert_eq!(forge.trigger_kind, AutomationTriggerKind::Github);
    assert_eq!(forge.trigger_event, "pull_request_opened");
}

#[test]
fn a_draft_saves_only_with_a_name_a_prompt_a_project_and_a_model() {
    let mut draft = draft();
    assert!(!draft_valid(&draft));
    draft.name = " Nightly ".into();
    draft.prompt = "Check".into();
    assert!(draft_valid(&draft));
    draft.cwd = "~".into();
    assert!(!draft_valid(&draft), "home is not a project");
    draft.cwd = "/work/app".into();
    draft.model.clear();
    assert!(!draft_valid(&draft));
    draft.model = "m".into();
    draft.prompt = "   ".into();
    assert!(!draft_valid(&draft));
}

#[test]
fn cron_and_filtered_triggers_are_not_editable_and_plain_ones_are() {
    let plain = create_trigger("t".into(), AutomationTriggerKind::Time, "daily");
    assert_eq!(plain.schedule_kind, AutomationScheduleKind::Daily);
    assert!(editable_trigger(&plain));
    let cron = AutomationTrigger {
        schedule_kind: AutomationScheduleKind::Cron,
        event: "cron".into(),
        cron: Some("*/5 * * * *".into()),
        ..plain.clone()
    };
    assert!(!editable_trigger(&cron));
    let daemon_written = AutomationTrigger {
        event: String::new(),
        schedule_kind: AutomationScheduleKind::Weekdays,
        ..plain.clone()
    };
    assert!(
        editable_trigger(&daemon_written),
        "a time trigger is read by its schedule kind, not its event"
    );
    let forge = create_trigger(
        "g".into(),
        AutomationTriggerKind::Github,
        "pull_request_opened",
    );
    assert!(editable_trigger(&forge));
    for changed in [
        AutomationTrigger {
            repo: "o/r".into(),
            ..forge.clone()
        },
        AutomationTrigger {
            labels: vec!["bug".into()],
            ..forge.clone()
        },
        AutomationTrigger {
            actor: "dependabot".into(),
            ..forge.clone()
        },
        AutomationTrigger {
            ignore_bots: true,
            ..forge.clone()
        },
        AutomationTrigger {
            event: "pushed".into(),
            ..forge.clone()
        },
    ] {
        assert!(!editable_trigger(&changed), "{changed:?}");
    }
    let unknown = AutomationTrigger {
        kind: AutomationTriggerKind::Unknown,
        ..forge
    };
    assert!(!editable_trigger(&unknown));
}

#[test]
fn time_choices_step_by_half_hours_and_keep_an_off_grid_time_first() {
    let options = time_options("09:00");
    assert_eq!(options.len(), 48);
    assert_eq!(
        (options[0].as_str(), options[47].as_str()),
        ("00:00", "23:30")
    );
    let custom = time_options("07:45");
    assert_eq!((custom.len(), custom[0].as_str()), (49, "07:45"));
}

#[test]
fn the_next_run_skips_weekends_for_weekdays_and_rolls_hourly_into_the_next_hour() {
    let friday_noon = ms(date(2026, 11, 13).at(12, 0, 0, 0));
    let weekdays = Schedule {
        kind: AutomationScheduleKind::Weekdays,
        minute: 0,
        time: "09:00",
        day_of_week: 1,
        cron: None,
    };
    assert_eq!(
        next_run_at(&weekdays, friday_noon, &TimeZone::UTC),
        Some(ms(date(2026, 11, 16).at(9, 0, 0, 0)))
    );
    let weekly = Schedule {
        kind: AutomationScheduleKind::Weekly,
        day_of_week: 5,
        time: "16:00",
        ..weekdays
    };
    assert_eq!(
        next_run_at(&weekly, friday_noon, &TimeZone::UTC),
        Some(ms(date(2026, 11, 13).at(16, 0, 0, 0)))
    );
    let hourly = Schedule {
        kind: AutomationScheduleKind::Hourly,
        minute: 0,
        ..weekly
    };
    assert_eq!(
        next_run_at(&hourly, friday_noon, &TimeZone::UTC),
        Some(ms(date(2026, 11, 13).at(13, 0, 0, 0)))
    );
}

#[test]
fn the_preview_names_the_day_time_and_zone() {
    let at = ms(date(2026, 11, 16).at(9, 0, 0, 0));
    let tz = TimeZone::fixed(Offset::constant(5));
    assert_eq!(gmt_offset_label(at, &tz), "GMT+5");
    let india = TimeZone::fixed(Offset::from_seconds(19_800).expect("an offset"));
    assert_eq!(gmt_offset_label(at, &india), "GMT+5:30");
    assert_eq!(
        next_run_preview(at, ClockFormat::TwentyFourHour, &TimeZone::UTC, &Plain),
        "Next run Mon 11/16, 09:00 UTC"
    );
}
