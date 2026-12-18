use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{Hsla, Rgba};
use minicode_app_client::rules::activity::{
    ActivityGroup, ActivityKind, ActivityStep, activity_groups,
};
use minicode_app_client::rules::agent_rows::{
    AgentRowStatus, AgentStatusFields, FollowedAgentStatus, agent_live_status, agent_row_status,
    agent_row_time,
};
use minicode_app_client::rules::agent_tree::{
    AgentTreeRow, RowAgentStatus, aggregate_row_status, chain_label,
};
use minicode_app_client::rules::app_search::{
    AppSearchHit, SearchScope, flatten_grouped, group_hits, merge_hits,
};
use minicode_app_client::rules::app_shortcuts::{
    KeyPress, KeybindingOverride, ShortcutEvent, app_keybindings, app_shortcut_for,
    command_pressed, custom_holders, default_event_chord, search_scope_shortcut_for,
    zoom_action_for,
};
use minicode_app_client::rules::appearance::{
    Paint, ProjectFields, folder_accent, resolve_project_appearance, session_badges, session_mascot,
};
use minicode_app_client::rules::attachments::{
    attachment_category, attachment_meta, attachment_mime,
};
use minicode_app_client::rules::blobs::{BlobRead, BlobStep};
use minicode_app_client::rules::catalog::{
    PickerKind, PickerSkill, commands_as_skills, merge_catalog, slash_kinds,
};
use minicode_app_client::rules::composer_action::{ComposerPrimaryInput, composer_primary_action};
use minicode_app_client::rules::edit_last_turn::{can_edit_last_turn, last_user_turn_block};
use minicode_app_client::rules::follow_up::{
    CONTINUE_PROMPT, EditHold, QueuedEdit, SentPlace, edit_hold_notice, edit_hold_now,
    follow_up_method, queued_edit_changed, sent_place,
};
use minicode_app_client::rules::labels::{handoff_label, session_display_title, session_id_line};
use minicode_app_client::rules::machine_status::{
    BannerAction, BannerTone, CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, ConnectionState,
    ConnectionTone, LinkState, MachineConnection, MachineStatusKind, Offline, Progress,
    UpdateNeeded, connection_shown, connection_status_kind, connection_tone, connection_word,
    machine_duration, machine_status_kind, unheld_daemon_state,
};
use minicode_app_client::rules::machine_status::{
    BannerContext, BannerInfo, BannerMachine, Clock, ConnectionLine, MachineBanner, banner_info,
    connection_line, machine_banners, machine_status_text,
};
use minicode_app_client::rules::native_agents::{
    NativeStatusKind, native_agent_status, native_agents_for_call,
};
use minicode_app_client::rules::notes::{note_title, unwrap_markdown};
use minicode_app_client::rules::pairing_qr::{minted_at, qr_path};
use minicode_app_client::rules::paths::project_name;
use minicode_app_client::rules::questions::{
    QuestionAnswer, QuestionPageMove, QuestionPages, attach_question_files, choose_question_option,
    continue_question_page, previous_question_page, question_page, skip_question_page,
    write_question_answer,
};
use minicode_app_client::rules::requests::{
    ApprovalRequest, TurnRequest, active_run, approval_request, approvals, open_request,
    plan_cancel, running_turn_harness, waiting_requests,
};
use minicode_app_client::rules::session_list::{
    ActivityEntry, OrderEntry, SessionPlaces, SessionRowStatus, WorkingKeys, flat_list_roots,
    hold_working_places, is_session_busy, is_unseen, order_sessions_by_activity,
    order_sessions_by_priority, session_activity_at, session_places, session_row_indicator,
    session_row_status, status_priority,
};
use minicode_app_client::rules::session_sync::{
    Applied, ListApplied, apply_session_list_event, apply_session_sync,
};
use minicode_app_client::rules::session_turns::{
    EnvelopeKind, ReplyPart, Turn, TurnNoticeKind, TurnViewState, compaction_line, group_turns,
    open_turn_request, turn_status,
};
use minicode_app_client::rules::skills::{
    SlashKind, is_markdown_blockquote_position, slash_text_parts, slash_token_at,
};
use minicode_app_client::rules::subagents::{subagent_brief, subagent_name};
use minicode_app_client::rules::task_list::task_list_progress_label;
use minicode_app_client::rules::time::{
    AgoStyle, ClockFormat, format_ago, format_clock, format_clock_text, format_date,
    format_day_label, format_day_time, format_elapsed, format_relative,
};
use minicode_app_client::rules::tool_calls::{edit_verb, is_failed_status};
use minicode_app_client::rules::turn_items::{
    PhaseKind, ToolCallDisplay, TurnItem, activity_phase_title, activity_still_running,
    build_activity_phases, compaction_turn_items, group_turn_items, initial_thinking_index,
    is_hidden_tool, is_subagent_block, last_activity_index, resolve_tool_call_display,
    tool_call_label, tool_call_state, tool_category, tool_preview, turn_work_status,
};
use minicode_app_client::rules::turn_metrics::{format_metric_count, turn_metrics_summary};
use minicode_app_client::rules::work_hold::{
    WorkEntry, WorkHolds, hold_work, is_work_over, work_hold_deadline,
};
use minicode_app_client::rules::work_status::{
    BackgroundTasks, BackgroundWork, WorkStatus, background_wait_status, wake_line,
    work_items_of_blocks, work_status, work_summary_line,
};
use minicode_app_client::rules::work_status::{CallState, WorkKind};
use minicode_connection::client_requests::{ClientRequests, Effect as ClientRequestEffect, Ticket};
use minicode_connection::testing::run_terminal_input_trace;
use minicode_display::session_title::format_session_title;
use minicode_display::shell_intent::{ShellIntent, infer_shell_intent, unwrap_shell_command};
use minicode_display::tool_title::{ToolTitle, compose_tool_title, is_weak_tool_title};
use minicode_minibot_logic::rules::activity::{TurnEntry, background_output, turn_activity};
use minicode_minibot_logic::rules::agent_reports::{agent_receipts, session_tone};
use minicode_minibot_logic::rules::agent_status::{
    AgentStatusKind, AgentStatusView, AgentTone, conversation_status, session_agent_status,
};
use minicode_minibot_logic::rules::island::{Failure, IslandRead, LocalService, machine_island};
use minicode_minibot_logic::rules::last_read::first_unread_turn;
use minicode_minibot_logic::rules::queue::{agent_steers, queued_automation, queued_message_copy};
use minicode_minibot_logic::rules::turn_errors::{
    full_disk_access_guide, full_disk_access_unread, retryable_turn_id, turn_error_card,
};
use minicode_notifications::testing::{run_activity_trace, run_delivery_trace};
use minicode_notifications::{
    Cue, NotificationPresenter, ShouldNotify, Subject, alert_class, present_notifications,
    should_notify,
};
use minicode_platform::date::SystemDateText;
use minicode_protocol::WireError;
use minicode_protocol::backend::ClientReply;
use minicode_protocol::context::{Command, SkillList};
use minicode_protocol::notifications::Notification;
use minicode_protocol::sessions::{
    Block, HostSession, HostSessionSummary, NativeAgent, PreviewKind, SessionSync,
    SessionsListEvent, UserQuestion,
};
use minicode_syntax::editor::{EditorLanguage, MAX_FORMAT_CHARS, language_for_path};
use minicode_theme::{
    Appearance, EDITOR_HEADING_TOKEN, EDITOR_PALETTE, PROJECT_COLORS, Rgb, derive_theme,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[path = "vectors/basics.rs"]
mod basics;
mod rules;
use basics::*;
#[path = "vectors/machines.rs"]
mod machines;
use machines::*;
#[path = "vectors/runtime.rs"]
mod runtime;
use runtime::*;
#[path = "vectors/catalog.rs"]
mod catalog;
use catalog::*;
#[path = "vectors/turns.rs"]
mod turns;
use turns::*;
#[path = "vectors/activity.rs"]
mod activity;
use activity::*;
#[path = "vectors/minibot.rs"]
mod minibot;
use minibot::*;
#[path = "vectors/subagents.rs"]
mod subagents;
use subagents::*;
#[path = "vectors/visuals.rs"]
mod visuals;
use visuals::*;

const CHANNEL_TOLERANCE: f64 = 0.5;
const BYTE_ROUNDED_TOLERANCE: f64 = 0.51;

#[derive(Deserialize)]
struct ManifestEntry {
    id: String,
    file: String,
    native: Option<bool>,
}

type Module = fn(&Value) -> Result<(), String>;

fn module(id: &str) -> Option<Module> {
    match id {
        "collation/order" => Some(rules::skills::collation),
        "theme/derive" => Some(theme_derive),
        "theme/providers" => Some(provider_tints),
        "connections/remote-model-settings" => Some(remote_model_settings),
        "providers/folder-save-problem" => Some(folder_save_problem),
        "machines/history" => Some(rules::machines::history),
        "machines/identity" => Some(rules::machines::identity),
        "machines/icons" => Some(rules::machines::icons),
        "machines/same-connection" => Some(rules::machines::same),
        "accounts/view" => Some(rules::accounts::view),
        "accounts/store" => Some(rules::account_store::store),
        "accounts/login-usage" => Some(rules::accounts::login_usage_cases),
        "accounts/rate-limits" => Some(rules::accounts::rate_limits),
        "accounts/window" => Some(rules::accounts::window),
        "accounts/rotation" => Some(rules::accounts::rotation),
        "accounts/cli-path-problem" => Some(rules::accounts::cli_path),
        "accounts/folder-problem" => Some(rules::accounts::folder),
        "models/availability" => Some(rules::models::availability),
        "models/picker" => Some(rules::models::picker),
        "models/settings" => Some(rules::models::settings),
        "models/fallbacks" => Some(rules::models::fallbacks),
        "models/catalog" => Some(rules::models::catalog),
        "appearance/prefs" => Some(rules::prefs::appearance),
        "appearance/ui-scale" => Some(rules::prefs::ui_scale),
        "settings/merge" => Some(rules::prefs::merge),
        "workspace/open" => Some(rules::workspace::open),
        "workspace/pin" => Some(rules::workspace::pin),
        "workspace/close-plan" => Some(rules::workspace::close_plan),
        "workspace/open-session" => Some(rules::workspace::open_session),
        "workspace/releasable" => Some(rules::workspace::releasable),
        "workspace/visits" => Some(rules::workspace::visits),
        "workspace/normalize" => Some(rules::workspace::normalize),
        "workspace/snapshot" => Some(rules::workspace::snapshot),
        "workspace/project-return" => Some(rules::workspace::project_return),
        "workspace/editor-blockers" => Some(rules::workspace::editor_blockers),
        "workspace/tab-keys" => Some(rules::workspace::tab_keys),
        "providers/harness-login" => Some(rules::accounts::harness_login),
        "terminal/chip-label" => Some(rules::workspace::chip_label),
        "terminal/title" => Some(rules::workspace::title),
        "terminal/chrome" => Some(rules::workspace::chrome),
        "files/validate-name" => Some(rules::files::validate_name),
        "files/segments" => Some(rules::files::segments),
        "files/dirs-touched" => Some(rules::files::dirs_touched),
        "files/rank" => Some(rules::files::rank),
        "files/markdown-links" => Some(rules::files::markdown_links),
        "files/image-path" => Some(rules::files::image_path),
        "files/document-image-path" => Some(rules::files::document_image_path),
        "files/markdown-source" => Some(rules::files::markdown_source),
        "git/cwd-resource" => Some(rules::files::cwd_resource),
        "editor/literal-search" => Some(rules::files::editor_literal_search),
        "editor/regex-replacement" => Some(rules::files::regex_replacement),
        "files/document-image-mime" => Some(rules::files::document_image_mime),
        "git/worktree-reservations" => Some(rules::git::worktree_reservations),
        "files/sniff-image" => Some(rules::files::sniff_image),
        "git/change-tree" => Some(rules::git::change_tree),
        "git/graph" => Some(rules::git::graph),
        "git/pr-diff" => Some(rules::git::pr_diff),
        "git/working-tree" => Some(rules::git::working_tree),
        "git/text" => Some(rules::git::text),
        "git/diff-comment" => Some(rules::git::diff_comment),
        "editor/line-endings" => Some(rules::files::line_endings),
        "editor/selection-reference" => Some(rules::files::selection_reference),
        "skills/slash-token-at" => Some(skills_slash_token_at),
        "reminders/time" => Some(rules::reminders::time),
        "time/next-run" => Some(rules::automations::next_run),
        "time/clock-times-in" => Some(rules::automations::clock_times),
        "automations/status-look" => Some(rules::automations::status_look),
        "automations/mention-parts" => Some(rules::automations::mention_parts),
        "automations/run-place" => Some(rules::automations::run_places),
        "skill-document/frontmatter" => Some(rules::skill_document::frontmatter),
        "skill-document/document" => Some(rules::skill_document::document),
        "skill-document/unread-header" => Some(rules::skill_document::unread_header),
        "skills/is-markdown-blockquote-position" => Some(skills_is_markdown_blockquote_position),
        "skills/slash-text-parts" => Some(skills_slash_text_parts),
        "composer-action/primary" => Some(composer_action_primary),
        "session-list/row-status" => Some(session_list_row_status),
        "session-list/row-indicator" => Some(session_list_row_indicator),
        "session-list/order" => Some(session_list_order),
        "session-list/activity-order" => Some(session_list_activity_order),
        "session-list/work-hold" => Some(session_list_work_hold),
        "session-list/working-order" => Some(session_list_working_order),
        "session-list/flat-list-roots" => Some(session_list_flat_list_roots),
        "paths/project-name" => Some(paths_project_name),
        "paths/pretty-cwd" => Some(paths_pretty_cwd),
        "appearance/project" => Some(appearance_project),
        "appearance/palette" => Some(appearance_palette),
        "visuals/colors" => Some(visual_colors),
        "visuals/series" => Some(visual_series),
        "visuals/numbers" => Some(visual_numbers),
        "visuals/svg-markup" => Some(visual_svg_markup),
        "appearance/folder-accent" => Some(appearance_folder_accent),
        "skills/commands-as-skills" => Some(skills_commands_as_skills),
        "skills/merge-catalog" => Some(skills_merge_catalog),
        "skills/slash-kinds" => Some(skills_slash_kinds),
        "skills/rank" => Some(rules::skills::rank),
        "skills/replace-slash-token" => Some(rules::skills::replace_slash),
        "mcp/new-tag" => Some(rules::mcp::new_tag),
        "mcp/tag-parts" => Some(rules::mcp::tag_parts),
        "mcp/tagged-servers" => Some(rules::mcp::tagged_servers),
        "mcp/context-text" => Some(rules::mcp::context_text),
        "mcp/picker-servers" => Some(rules::mcp::picker_servers),
        "labels/session-display-title" => Some(labels_session_display_title),
        "labels/handoff" => Some(labels_handoff),
        "labels/session-id-line" => Some(labels_session_id_line),
        "labels/format-session-title" => Some(labels_format_session_title),
        "labels/backend" => Some(rules::labels::backend),
        "session-search/normalize" => Some(rules::session_search::normalize),
        "session-search/rank" => Some(rules::session_search::rank),
        "session-search/message-matches" => Some(rules::session_search::message_matches),
        "host/pairing-link" => Some(rules::labels::pairing_link),
        "edit-last-turn/editable" => Some(edit_last_turn_editable),
        "notes/title" => Some(notes_title),
        "task-list/progress" => Some(task_list_progress),
        "appearance/session-mascot" => Some(appearance_session_mascot),
        "appearance/session-badges" => Some(appearance_session_badges),
        "notes/unwrap-markdown" => Some(notes_unwrap_markdown),
        "inbox/media-url" => Some(inbox_media_urls),
        "inbox/check-url" => Some(inbox_check_urls),
        "notifications/repository-url" => Some(notification_repository_urls),
        "machine-storage/notice" => Some(machine_storage_notice),
        "machine-status/kind" => Some(machine_status_kind_cases),
        "machine-status/words" => Some(machine_status_words),
        "machine-status/duration" => Some(machine_status_duration),
        "machine-status/status-text" => Some(machine_status_status_text),
        "machine-status/timings" => Some(machine_status_timings),
        "machine-status/daemon-state" => Some(machine_status_daemon_state),
        "machine-status/state-words" => Some(machine_status_state_words),
        "machine-status/banner-info" => Some(machine_status_banner_info),
        "machine-status/connection-line" => Some(machine_status_connection_line),
        "machine-status/banners" => Some(machine_status_banners),
        "follow-up/send" => Some(follow_up_send),
        "follow-up/edit-hold" => Some(follow_up_edit_hold),
        "follow-up/edit-changed" => Some(follow_up_edit_changed),
        "minibot-machines/island" => Some(minibot_machines_island),
        "minibot-machines/cpu-bars" => Some(minibot_machines_cpu_bars),
        "minibot-home/state" => Some(minibot_home_state),
        "minibot-home/name-problem" => Some(minibot_home_name_problem),
        "minibot-home/resolve-machine" => Some(minibot_home_resolve_machine),
        "minibot-home/keep-in-mind" => Some(minibot_home_keep_in_mind),
        "minibot-accounts/primary-action" => Some(minibot_accounts_primary_action),
        "minibot-accounts/menu-actions" => Some(minibot_accounts_menu_actions),
        "minibot-accounts/places" => Some(minibot_accounts_places),
        "minibot-accounts/use-confirmation" => Some(minibot_accounts_use_confirmation),
        "minibot-accounts/save-label" => Some(minibot_accounts_save_label),
        "minibot-agent-options/options" => Some(minibot_agent_options),
        "minibot-agent-options/picked-agent" => Some(minibot_picked_agent),
        "minibot-agent-options/row-model" => Some(minibot_row_model),
        "minibot-agent-options/switch-question" => Some(minibot_switch_question),
        "minibot-agent-options/side-chat-agent" => Some(minibot_side_chat_agent),
        "minibot-agent-options/effort" => Some(minibot_effort),
        "minibot-background-stops/trace" => Some(minibot_background_stops_trace),
        "minibot-background-tasks/rows" => Some(rules::background::rows),
        "minibot-machine-tools/connector-rows" => Some(minibot_connector_rows),
        "minibot-machine-tools/connectors-health-note" => Some(minibot_connectors_health_note),
        "minibot-machine-tools/skill-rows" => Some(minibot_skill_rows),
        "minibot-machine-tools/skills-cut-short" => Some(minibot_skills_cut_short),
        "minibot-routines/upsert" => Some(minibot_routines_upsert),
        "minibot-routines/schedule-label" => Some(minibot_routines_schedule_label),
        "minibot-routines/with-schedule" => Some(minibot_routines_with_schedule),
        "minibot-machines/meters" => Some(minibot_machines_meters),
        "minibot-machines/service" => Some(minibot_machines_service),
        "minibot-machines/devices" => Some(minibot_machines_devices),
        "minibot-machines/glyphs" => Some(rules::labels::glyphs),
        "session-sync/apply" => Some(session_sync_apply),
        "session-sync/trace" => Some(session_sync_trace),
        "host/client-requests" => Some(host_client_requests),
        "host/terminal-input" => Some(host_terminal_input),
        "diff/merge" => Some(rules::diff::merge),
        "diff/line-diff" => Some(rules::diff::line_diffs),
        "diff/chunks" => Some(rules::diff::chunks),
        "diff/update-b" => Some(rules::diff::update),
        "diff/unified" => Some(rules::diff::unified),
        "diff/fold-reveal" => Some(rules::diff::fold_reveal),
        "diff/window" => Some(rules::diff::window),
        "diff/stage-chunk" => Some(rules::diff::stage_chunk),
        "diff/revert-chunk" => Some(rules::diff::revert_chunk),
        "editor/palette" => Some(editor_palette),
        "editor/languages" => Some(editor_languages),
        "editor/format-limit" => Some(editor_format_limit),
        "editor/token-corpus" => Some(editor_token_corpus),
        "notifications/should-notify" => Some(notifications_should_notify),
        "notifications/alert-class" => Some(notifications_alert_class),
        "notifications/present" => Some(notifications_present),
        "notifications/delivery" => Some(notifications_delivery),
        "notifications/activity" => Some(notifications_activity),
        "session-sync/list-event" => Some(session_sync_list_event),
        "tool-calls/shell-intent" => Some(tool_calls_shell_intent),
        "tool-calls/compose-title" => Some(tool_calls_compose_title),
        "tool-calls/words" => Some(tool_calls_words),
        "requests/approval-request" => Some(requests_approval_request),
        "requests/session" => Some(requests_session),
        "questions/pages" => Some(questions_pages),
        "session-turns/group" => Some(session_turns_group),
        "session-turns/compaction-line" => Some(session_turns_compaction_line),
        "blobs/read" => Some(blobs_read),
        "attachments/describe" => Some(attachments_describe),
        "activity/groups" => Some(activity_groups_vector),
        "turn-items/turn" => Some(turn_items_turn),
        "turn-items/tool-call" => Some(turn_items_tool_call),
        "agent-rows/status" => Some(agent_rows_status),
        "agent-rows/time" => Some(agent_rows_time),
        "agents/chain-label" => Some(agents_chain_label),
        "agents/aggregate-row-status" => Some(agents_aggregate_row_status),
        "minibot-subagents/panel" => Some(minibot_subagent_panel),
        "minibot-subagents/summary" => Some(minibot_subagent_summary),
        "minibot-subagents/run-view" => Some(minibot_subagent_run_view),
        "minibot-subagents/session-mascot" => Some(minibot_session_mascot),
        "minibot-subagents/archived-side-chats" => Some(minibot_archived_side_chats),
        "minibot-turns/activity" => Some(minibot_turn_activity),
        "minibot-turns/background-output" => Some(minibot_background_output),
        "minibot-turns/session-agent-status" => Some(minibot_session_agent_status),
        "minibot-turns/conversation-status" => Some(minibot_conversation_status),
        "minibot-turns/agent-receipts" => Some(minibot_agent_receipts),
        "minibot-turns/queued" => Some(minibot_queued),
        "minibot-turns/session-tone" => Some(minibot_session_tone),
        "minibot-turns/turn-errors" => Some(minibot_turn_errors),
        "minibot-turns/first-unread" => Some(minibot_first_unread),
        "minibot-turns/full-disk-access" => Some(minibot_full_disk_access),
        "work-status/status" => Some(work_status_status),
        "work-status/background" => Some(work_status_background),
        "work-status/wake" => Some(work_status_wake),
        "time/relative" => Some(time_relative),
        "time/ago" => Some(time_ago),
        "time/date" => Some(time_date),
        "time/clock" => Some(time_clock),
        "time/clock-text" => Some(time_clock_text),
        "time/day-time" => Some(time_day_time),
        "time/day-label" => Some(time_day_label),
        "time/elapsed" => Some(time_elapsed),
        "search/merge" => Some(search_merge),
        "shortcuts/resolve" => Some(shortcuts_resolve),
        "shortcuts/defaults" => Some(shortcuts_defaults),
        "pairing/qr-path" => Some(pairing_qr_path),
        "pairing/minted-at" => Some(pairing_minted_at),
        "turn-metrics/count" => Some(turn_metrics_count),
        "turn-metrics/summary" => Some(turn_metrics_summary_cases),
        "subagents/name" => Some(subagents_name),
        "native-agents/status" => Some(native_agents_status),
        "native-agents/for-call" => Some(native_agents_for_call_cases),
        _ => None,
    }
}

fn shared_vectors() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/core/vectors")
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{} is not JSON: {error}", path.display()))
}

fn run_manifest(dir: &Path) -> Result<Vec<String>, Vec<String>> {
    let manifest: Vec<ManifestEntry> = read_json(&dir.join("manifest.json"))
        .and_then(|value| {
            serde_json::from_value(value).map_err(|error| format!("manifest.json: {error}"))
        })
        .map_err(|error| vec![error])?;
    let mut passed = Vec::new();
    let mut failed = Vec::new();
    for entry in manifest {
        if entry.native == Some(false) {
            continue;
        }
        let Some(run) = module(&entry.id) else {
            failed.push(format!(
                "no Rust implementation for vector module {}; add it to desktop/crates/vectors/tests/vectors.rs",
                entry.id
            ));
            continue;
        };
        match read_json(&dir.join(&entry.file)).and_then(|cases| run(&cases)) {
            Ok(()) => passed.push(format!("vectors: {} ok", entry.id)),
            Err(error) => failed.push(format!("vectors: {} failed: {error}", entry.id)),
        }
    }
    if failed.is_empty() {
        Ok(passed)
    } else {
        Err(failed)
    }
}

mod vectors {
    use super::*;

    #[test]
    #[allow(
        clippy::print_stdout,
        reason = "the runner prints one line per vector module"
    )]
    fn every_manifest_module_passes() {
        match run_manifest(&shared_vectors()) {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
            }
            Err(failures) => panic!("{}", failures.join("\n")),
        }
    }

    #[test]
    fn a_manifest_id_without_an_implementation_fails() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join("manifest.json"),
            r#"[{ "id": "planted/none", "package": "@minicode/core", "file": "planted/none.json", "kind": "pure" }]"#,
        )
        .expect("write manifest");
        assert_eq!(
            run_manifest(dir.path()),
            Err(vec![
                "no Rust implementation for vector module planted/none; add it to desktop/crates/vectors/tests/vectors.rs"
                    .to_owned()
            ])
        );
    }

    #[test]
    fn only_explicitly_excluded_manifest_entries_skip_native_implementation_checks() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join("manifest.json"),
            r#"[
                { "id": "planted/excluded", "file": "unused.json", "native": false },
                { "id": "planted/included", "file": "unused.json", "native": true }
            ]"#,
        )
        .expect("write manifest");
        assert_eq!(
            run_manifest(dir.path()),
            Err(vec![
                "no Rust implementation for vector module planted/included; add it to desktop/crates/vectors/tests/vectors.rs"
                    .to_owned()
            ])
        );
    }

    #[test]
    fn a_colour_off_by_one_byte_fails() {
        let cases: Value = serde_json::from_str(
            &std::fs::read_to_string(shared_vectors().join("theme/derive.json"))
                .expect("read vectors"),
        )
        .expect("parse vectors");
        let mut planted = cases.clone();
        planted[0]["output"]["bg"] = Value::String("rgb(24, 23, 23)".into());
        assert!(theme_derive(&cases).is_ok());
        let error = theme_derive(&planted).expect_err("one byte off must fail");
        assert!(error.contains("bg is"), "{error}");
    }

    const PROJECTING_READERS: [(Module, &str, usize, &str); 17] = [
        (session_sync_apply, "session-sync/apply.json", 0, ""),
        (session_sync_apply, "session-sync/apply.json", 0, "/next"),
        (
            session_sync_apply,
            "session-sync/apply.json",
            0,
            "/next/session/blocks/2",
        ),
        (
            session_sync_trace,
            "session-sync/trace.json",
            0,
            "/0/next/session",
        ),
        (
            session_sync_list_event,
            "session-sync/list-event.json",
            0,
            "",
        ),
        (
            session_sync_list_event,
            "session-sync/list-event.json",
            1,
            "/rows/2",
        ),
        (
            minibot_routines_upsert,
            "minibot-routines/upsert.json",
            0,
            "",
        ),
        (
            minibot_routines_upsert,
            "minibot-routines/upsert.json",
            0,
            "/triggers/0",
        ),
        (
            minibot_routines_with_schedule,
            "minibot-routines/with-schedule.json",
            0,
            "",
        ),
        (
            session_turns_group,
            "session-turns/group.json",
            23,
            "/turns/1/limit",
        ),
        (
            session_turns_group,
            "session-turns/group.json",
            15,
            "/turns/2/wake",
        ),
        (
            session_turns_group,
            "session-turns/group.json",
            5,
            "/open/question",
        ),
        (
            session_turns_group,
            "session-turns/group.json",
            5,
            "/turns/1/request/question",
        ),
        (editor_token_corpus, "editor/token-corpus.json", 0, ""),
        (
            minibot_subagent_summary,
            "minibot-subagents/summary.json",
            0,
            "/0",
        ),
        (
            minibot_subagent_panel,
            "minibot-subagents/panel.json",
            0,
            "",
        ),
        (
            minibot_subagent_run_view,
            "minibot-subagents/run-view.json",
            0,
            "/0",
        ),
    ];

    fn planted(file: &str, case: usize, pointer: &str, value: Value) -> Value {
        let mut cases = read_json(&shared_vectors().join(file)).expect("read vectors");
        cases[case]["output"]
            .pointer_mut(pointer)
            .and_then(Value::as_object_mut)
            .unwrap_or_else(|| panic!("{file} case {case} has no object at {pointer}"))
            .insert("plantedField".into(), value);
        cases
    }

    fn field_path(pointer: &str) -> String {
        pointer
            .split('/')
            .skip(1)
            .map(|segment| match segment.parse::<usize>() {
                Ok(index) => format!("[{index}]"),
                Err(_) => format!(".{segment}"),
            })
            .collect::<String>()
    }

    #[test]
    fn a_new_output_field_of_any_value_fails_every_projecting_reader() {
        for (run, file, case, pointer) in PROJECTING_READERS {
            let path = format!("output{}.plantedField", field_path(pointer));
            for value in [
                json!("planted"),
                json!(true),
                json!(7),
                json!(["planted"]),
                json!(false),
                Value::Null,
                json!(0),
                json!(""),
                json!([]),
                json!({}),
            ] {
                let error = run(&planted(file, case, pointer, value.clone()))
                    .expect_err(&format!("{file} case {case} ignored {path} = {value}"));
                assert!(error.contains("plantedField"), "{file}: {error}");
            }
        }
    }

    fn omitting(output: Value, omits: &[(&str, &str)]) -> Result<(), String> {
        let cases = json!([{ "input": null, "output": output }]);
        typed_cases_omitting(
            &cases,
            omits,
            |output| {
                let mut kept = output.clone();
                if let Some(rows) = kept["rows"].as_array_mut() {
                    for row in rows {
                        row.as_object_mut().map(|row| row.remove("skipped"));
                    }
                }
                Ok(kept)
            },
            |_| Ok(json!({ "rows": [{ "id": 1 }, { "id": 2 }] })),
        )
    }

    #[test]
    fn only_a_listed_omission_at_its_path_and_value_is_normalized() {
        let listed = [("output.rows[].skipped", "false")];
        let rows =
            |skipped: Value| json!({ "rows": [{ "id": 1, "skipped": skipped }, { "id": 2 }] });
        assert_eq!(omitting(rows(json!(false)), &listed), Ok(()));
        for other in [json!(true), Value::Null, json!(0)] {
            let error = omitting(rows(other.clone()), &listed).expect_err("an unlisted value");
            assert!(error.contains("output.rows[0].skipped"), "{error}");
        }
        let error = omitting(rows(json!(false)), &[]).expect_err("an unlisted omission");
        assert!(error.contains("output.rows[0].skipped = false"), "{error}");
        let error = omitting(json!({ "rows": [{ "id": 1 }, { "id": 2 }] }), &listed)
            .expect_err("a stale listed omission");
        assert!(
            error.contains("never occur, remove them: output.rows[].skipped = false"),
            "{error}"
        );
    }
}
