use std::cell::{Cell, RefCell};
use std::time::Duration;

use gpui::{
    Context, Entity, Modifiers, Point, Render, ScrollDelta, ScrollWheelEvent, TestAppContext,
    TouchPhase, VisualTestContext, list, point, size,
};
use jiff::tz::TimeZone;
use minicode_app_client::rules::time::ClockFormat;
use minicode_platform::date::SystemDateText;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use serde_json::{Value, json};

use super::*;
use crate::activity::live_window_height;
use crate::photos::files_look;
use minicode_app_client::rules::attachments::MAX_ATTACHMENT_BYTES;
use minicode_app_client::rules::blobs::Blob;
use minicode_app_client::rules::message_foot::worked_for;
use minicode_ui::photos::decoded_image;

mod agents;
mod automation_messages;
mod changes;
mod code_scroll;
mod head_row;
mod keyboard;
mod limits;
#[cfg(target_os = "macos")]
mod link_captures;
mod messages;
#[cfg(target_os = "macos")]
mod orb_parity;
mod prose_links;
mod references;
mod sent_files;
mod simple;
mod stack;
mod user_style;
#[cfg(target_os = "macos")]
mod vivid;
mod work;

const REPLY: &str = "Here it is:\n\n```3:3:src/main.rs\nfn main() {}\n```\n";

fn session(blocks: Value) -> HostSession {
    serde_json::from_value(json!({
        "projectId": "p1", "app": "minicode", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 2,
        "session": {
            "id": "s1", "harness": "claude", "model": "opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Main", "cwd": "/tmp/p1", "blocks": blocks
        }
    }))
    .expect("a host session")
}

fn asked_and_answered(answer: &str) -> HostSession {
    session(json!([
        { "role": "user", "id": "u1", "text": "Show main" },
        { "role": "assistant", "id": "a1", "text": answer }
    ]))
}

#[derive(Default)]
struct Seen {
    copied: RefCell<Vec<String>>,
    opened: RefCell<Vec<CodePath>>,
    turn_copies: RefCell<Vec<(String, String)>>,
    continued: RefCell<Vec<Option<String>>>,
}

fn utc_clock() -> Clock {
    Clock {
        tz: TimeZone::UTC,
        text: Rc::new(SystemDateText::new(Some("en-US"))),
        format: ClockFormat::TwelveHour,
    }
}

struct Host {
    transcript: Transcript,
    seen: Rc<Seen>,
    ticked: Option<Ticked<WorkStatus>>,
    approvals: Vec<(String, String)>,
    editing: bool,
    drafts: Vec<(&'static str, String)>,
    notes: Vec<(String, String)>,
    opened: Vec<String>,
    native_ticked: HashMap<String, Ticked<WorkStatus>>,
    photos_opened: Vec<String>,
    galleries_opened: Vec<(Vec<String>, usize)>,
    videos_played: Vec<String>,
    user_accent: bool,
    history: bool,
    theme: minicode_theme::Theme,
    notes_enabled: bool,
    find: Option<FindPaint>,
    shown_tasks: Option<String>,
    appear: bool,
}

impl Host {
    fn new(transcript: Transcript) -> Self {
        Self {
            transcript,
            seen: Rc::new(Seen::default()),
            ticked: None,
            approvals: Vec::new(),
            editing: false,
            drafts: Vec::new(),
            notes: Vec::new(),
            opened: Vec::new(),
            native_ticked: HashMap::new(),
            photos_opened: Vec::new(),
            galleries_opened: Vec::new(),
            videos_played: Vec::new(),
            user_accent: false,
            history: false,
            theme: derive_theme(&DEFAULT_APPEARANCE),
            notes_enabled: true,
            find: None,
            shown_tasks: None,
            appear: false,
        }
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let notes_enabled = self.notes_enabled;
        let look = reply_look(&theme, cx);
        let (copied, opened, turns) = (self.seen.clone(), self.seen.clone(), self.seen.clone());
        let host = cx.entity().downgrade();
        let phase_host = host.clone();
        let continued = self.seen.clone();
        let automation_host = host.clone();
        let open_photo: OpenPhoto = Rc::new({
            let host = phase_host.clone();
            move |gallery: minicode_ui::viewer::Gallery, _, cx| {
                let names = gallery.items().iter().map(|item| item.name.clone());
                let _ = host.update(cx, |host, _| {
                    host.photos_opened
                        .push(gallery.items()[gallery.start()].name.clone());
                    host.galleries_opened
                        .push((names.collect(), gallery.start()));
                });
            }
        });
        let open_session: OpenSessionAction = Rc::new({
            let host = phase_host.clone();
            move |row_id, _, cx| {
                let _ = host.update(cx, |host, _| host.opened.push(row_id.to_owned()));
            }
        });
        let actions = ReplyActions {
            open_diff: None,
            path_menu: None,
            open_inline_path: None,
            image: Some(self.transcript.image_renderer(open_photo.clone())),
            selection: None,
            open_subagent: None,
            open_automation: Some(Rc::new(move |automation_id, _, cx| {
                let _ = automation_host.update(cx, |host, _| {
                    host.opened.push(format!("automation:{automation_id}"))
                });
            })),
            open_accounts: Some(Rc::new({
                let host = phase_host.clone();
                move |_, cx| {
                    let _ = host.update(cx, |host, _| host.opened.push("accounts".to_owned()));
                }
            })),
            copy: Rc::new(move |text, _, _| copied.copied.borrow_mut().push(text.to_owned())),
            open_path: Rc::new(move |path, _, _| opened.opened.borrow_mut().push(path.clone())),
            copy_turn: Rc::new(move |id, text, _, _, _| {
                turns
                    .turn_copies
                    .borrow_mut()
                    .push((id.to_owned(), text.to_owned()))
            }),
            hover_metrics: Rc::new(move |id, hovered, _, cx| {
                let _ = host.update(cx, |host, cx| {
                    host.transcript.hover_metrics(id, hovered);
                    cx.notify();
                });
            }),
            continue_turn: Some(Rc::new(move |unsent, _, _| {
                continued
                    .continued
                    .borrow_mut()
                    .push(unsent.map(|user| user.text.clone()))
            })),
            toggle_subagent: Rc::new({
                let host = phase_host.clone();
                move |id, open, _, cx| {
                    let _ = host.update(cx, |host, cx| {
                        host.transcript.toggle_subagent(id, open);
                        cx.notify();
                    });
                }
            }),
            toggle_row: Rc::new({
                let host = phase_host.clone();
                move |id, open, _, cx| {
                    let _ = host.update(cx, |host, cx| {
                        host.transcript.toggle_row(id, open);
                        cx.notify();
                    });
                }
            }),
            send_draft: Some(Rc::new({
                let host = phase_host.clone();
                move |draft, _, cx| {
                    let _ = host.update(cx, |host, _| host.drafts.push(("send", draft.id.clone())));
                }
            })),
            remove_draft: Rc::new({
                let host = phase_host.clone();
                move |draft, _, cx| {
                    let _ =
                        host.update(cx, |host, _| host.drafts.push(("remove", draft.id.clone())));
                }
            }),
            play_file: Some(Rc::new({
                let host = phase_host.clone();
                move |file, _, cx| {
                    let _ = host.update(cx, |host, _| host.videos_played.push(file.name.clone()));
                }
            })),
            open_photo: open_photo.clone(),
            open_session: open_session.clone(),
            open_sender: open_session,
            toggle_note: notes_enabled.then(|| -> NoteAction {
                let host = phase_host.clone();
                Rc::new(move |block, text, _, cx| {
                    let _ = host.update(cx, |host, cx| {
                        host.notes.push((block.to_owned(), text.to_owned()));
                        host.transcript.set_note(block, Some("n1".to_owned()));
                        cx.notify();
                    });
                })
            }),
            edit_last_turn: Rc::new({
                let host = phase_host.clone();
                move |_, cx| {
                    let _ = host.update(cx, |host, cx| {
                        host.editing = !host.editing;
                        cx.notify();
                    });
                }
            }),
            toggle_phase: Rc::new({
                move |id, open, _, cx| {
                    let _ = phase_host.update(cx, |host, cx| {
                        host.transcript.toggle_phase(id, open);
                        cx.notify();
                    });
                }
            }),
        };
        let clock = utc_clock();
        let photos = files_look(&theme);
        div().size_full().flex().child(
            list(
                if self.history {
                    self.transcript.history_feed().state().clone()
                } else {
                    self.transcript.feed().state().clone()
                },
                cx.processor(move |host: &mut Host, index, window, cx| {
                    let paint = Paint {
                        live_height: live_window_height(window.viewport_size().height),
                        owner: cx.entity_id(),
                        now: cx.background_executor().now(),
                        theme: &theme,
                        look: &look,
                        actions: &actions,
                        clock: &clock,
                        ticked: host.ticked.as_ref(),
                        native_ticked: &host.native_ticked,
                        photos: &photos,
                        editing: host.editing,
                        find: host.find.as_ref(),
                        layout: TranscriptLayout::Chat,
                        anchor: None,
                        rise: None,
                        user_accent: host.user_accent,
                        reconnecting: false,
                        history: host.history,
                        appear: host.appear,
                        shown_tasks: host.shown_tasks.as_deref(),
                    };
                    if host.history {
                        return host.transcript.render_history_row(index, &paint);
                    }
                    host.transcript.render_row(
                        index,
                        &paint,
                        TurnTail {
                            approvals: if index + 1 == host.transcript.feed().rows().len() {
                                host.approvals
                                    .iter()
                                    .map(|(id, label)| {
                                        approval_card(
                                            id,
                                            label,
                                            div().into_any_element(),
                                            None,
                                            None,
                                            &theme,
                                        )
                                        .into_any_element()
                                    })
                                    .collect()
                            } else {
                                Vec::new()
                            },
                            ..TurnTail::default()
                        },
                    )
                }),
            )
            .size_full(),
        )
    }
}

fn mount_history<'a>(
    session: &HostSession,
    cx: &'a mut TestAppContext,
) -> (Rc<Seen>, &'a mut VisualTestContext) {
    let mut transcript = Transcript::default();
    transcript.sync(session);
    let (host, cx) = mount_history_host(transcript, cx);
    (host.read_with(cx, |host, _| host.seen.clone()), cx)
}

fn mount_history_host(
    transcript: Transcript,
    cx: &mut TestAppContext,
) -> (Entity<Host>, &mut VisualTestContext) {
    let (host, cx) = mount_host(transcript, cx);
    host.update(cx, |host, cx| {
        let turn = host
            .transcript
            .turns()
            .iter()
            .rev()
            .find(|turn| matches!(turn, Turn::Agent(_)))
            .expect("agent turn")
            .id()
            .to_owned();
        let focus = minicode_ui::focus::ButtonFocus::new(cx);
        host.transcript.toggle_history(&turn, focus);
        host.history = true;
        cx.notify();
    });
    cx.run_until_parked();
    (host, cx)
}

fn mount<'a>(
    host_session: &HostSession,
    cx: &'a mut TestAppContext,
) -> (Rc<Seen>, &'a mut VisualTestContext) {
    let mut transcript = Transcript::default();
    transcript.sync(host_session);
    mount_transcript(transcript, cx)
}

fn mount_transcript(
    transcript: Transcript,
    cx: &mut TestAppContext,
) -> (Rc<Seen>, &mut VisualTestContext) {
    let (host, cx) = mount_host(transcript, cx);
    let seen = cx.read_entity(&host, |host, _| host.seen.clone());
    (seen, cx)
}

fn mount_host(
    transcript: Transcript,
    cx: &mut TestAppContext,
) -> (Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
    });
    let host = Host::new(transcript);
    let (host, cx) = cx.add_window_view(move |_, _| host);
    cx.run_until_parked();
    (host, cx)
}

#[gpui::test]
fn a_reply_draws_as_markdown_and_its_code_blocks_path_and_copy_reach_the_app(
    cx: &mut TestAppContext,
) {
    let (seen, cx) = mount(&asked_and_answered(REPLY), cx);
    let bubble = cx
        .debug_bounds("user-turn-user:u1")
        .expect("the user's message is drawn");
    let path = cx
        .debug_bounds("markdown-code-path")
        .expect("the cited path is drawn");
    assert!(bubble.bottom() <= path.top(), "{bubble:?} above {path:?}");
    cx.simulate_click(path.center(), Modifiers::none());
    let copy = cx
        .debug_bounds("markdown-code-copy")
        .expect("the copy button is drawn");
    cx.simulate_click(copy.center(), Modifiers::none());
    assert_eq!(
        *seen.opened.borrow(),
        vec![CodePath {
            path: "src/main.rs".into(),
            line: Some(3)
        }]
    );
    assert_eq!(*seen.copied.borrow(), vec!["fn main() {}".to_owned()]);
}

#[gpui::test]
fn a_streamed_reply_changes_only_its_own_turn_and_a_gone_reply_drops_its_document(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let mut transcript = Transcript::default();
    let streaming = asked_and_answered("Hel");
    transcript.sync(&streaming);
    let before = transcript.feed().rows().to_vec();
    let mut streamed = streaming.clone();
    streamed.session.blocks[1] = Arc::new(
        serde_json::from_value(json!({ "role": "assistant", "id": "a1", "text": "Hello, world." }))
            .expect("an assistant block"),
    );
    transcript.sync(&streamed);
    let after = transcript.feed().rows().to_vec();
    assert_eq!(before.len(), 3);
    assert_eq!(before[0], after[0], "the user's turn keeps its row");
    assert_eq!(before[1].key, after[1].key);
    assert_ne!(
        before[1].signature, after[1].signature,
        "the reply's row is redrawn"
    );
    let texts = |transcript: &Transcript| {
        transcript
            .documents
            .values()
            .map(|document| document.text().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(texts(&transcript), vec!["Hello, world.".to_owned()]);
    transcript.sync(&session(
        json!([{ "role": "user", "id": "u1", "text": "Show main" }]),
    ));
    assert_eq!(texts(&transcript), Vec::<String>::new());
}

#[test]
fn consecutive_replies_each_take_a_feed_row_followed_by_the_tail() {
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        {"role":"user","id":"u1","text":"Ask","turn":{"runId":"r1","state":"settled"}},
        {"role":"assistant","id":"a1","text":"First."},
        {"role":"assistant","id":"a2","text":"Second."},
        {"role":"assistant","id":"a3","text":"Third."}
    ])));
    assert_eq!(
        transcript.feed().rows().len(),
        5,
        "the prompt, consecutive replies and tail each take a row"
    );
    assert_eq!(
        ["u1", "a1", "a2", "a3"].map(|id| transcript.row_of_block(id)),
        [Some(0), Some(1), Some(2), Some(3)]
    );
    assert_eq!(transcript.tail_row(), 4);
    assert_eq!(
        [0, 1, 3, 4, 5].map(|row| transcript.turn_of_row(row)),
        [Some(0), Some(1), Some(1), Some(1), None]
    );
}

fn agent_turns(host_session: &HostSession) -> Vec<Arc<AgentTurnView>> {
    let mut transcript = Transcript::default();
    transcript.sync(host_session);
    transcript
        .turns()
        .iter()
        .filter_map(|turn| match turn {
            Turn::Agent(agent) => Some(agent.clone()),
            Turn::User(_) => None,
        })
        .collect()
}

const NINE_AM_UTC: i64 = 1_793_955_600_000;

fn settled_turn(state: &str, extra: Value) -> HostSession {
    let mut user = json!({ "role": "user", "id": "u1", "text": "Build it", "startedAt": NINE_AM_UTC,
        "durationMs": 65_000, "turn": { "runId": "r1", "state": state, "dispatchedAt": NINE_AM_UTC } });
    user.as_object_mut()
        .expect("a user block")
        .extend(extra.as_object().expect("extra fields").clone());
    session(json!([user, { "role": "assistant", "id": "a1", "text": "The build passed." }]))
}

fn foot_of(host_session: &HostSession) -> Option<TurnFoot> {
    agent_turns(host_session).first().and_then(|turn| {
        let clock = utc_clock();
        turn_foot(turn, clock.format, &clock.tz, clock.text.as_ref())
    })
}

#[test]
fn a_settled_turn_ends_with_its_copy_how_long_it_worked_and_when_it_finished() {
    let foot = foot_of(&settled_turn("settled", json!({}))).expect("a settled turn has a foot");
    assert_eq!(foot.copy.as_deref(), Some("The build passed."));
    assert_eq!(foot.worked, "Worked for 1m 5s");
    let finished = foot
        .finished
        .expect("a turn with a start has a finish time");
    assert!(
        finished.starts_with("9:01") && finished.ends_with("AM"),
        "{finished}"
    );
    assert_eq!(worked_for(None), "Worked");
}

#[test]
fn a_running_or_unsent_turn_or_one_without_a_duration_has_no_foot() {
    assert_eq!(foot_of(&settled_turn("running", json!({}))), None);
    assert_eq!(
        foot_of(&settled_turn(
            "stopped",
            json!({ "turn": { "runId": "r1", "state": "stopped" } })
        )),
        None,
        "stopped before sending"
    );
    assert_eq!(
        foot_of(&settled_turn("settled", json!({ "durationMs": null }))),
        None
    );
    assert!(
        foot_of(&settled_turn("stopped", json!({}))).is_some(),
        "a stop after the harness took the turn keeps its foot"
    );
}

#[test]
fn only_the_last_segment_can_make_a_turn_footer() {
    let session = session(json!([
        { "role": "user", "id": "u1", "text": "First", "durationMs": 65000,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": NINE_AM_UTC } },
        { "role": "assistant", "id": "a1", "text": "Working." },
        { "role": "user", "id": "u2", "text": "And this too" },
        { "role": "assistant", "id": "a2", "text": "Done." }
    ]));
    let turns = agent_turns(&session);
    let clock = utc_clock();
    let foot = |turn| turn_foot(turn, clock.format, &clock.tz, clock.text.as_ref());
    assert_eq!(foot(&turns[0]), None);
    assert_eq!(
        foot(&turns[1]).expect("the final footer").worked,
        "Worked for 1m 5s"
    );
}

#[test]
fn the_foots_metrics_use_the_turns_own_duration_for_the_output_rate() {
    let measured = json!({ "turnMetrics": { "outputTokens": 6500, "inputTokens": 1200 } });
    let summary = foot_of(&settled_turn("settled", measured))
        .and_then(|foot| foot.metrics)
        .expect("a turn with token counts carries a summary");
    assert_eq!(summary.headline, "Output 100 tok/s");
    assert_eq!(summary.detail, "1.2K input · 6.5K output");
    let unmeasured = foot_of(&settled_turn("settled", json!({ "turnMetrics": {} })))
        .expect("the turn still has its foot");
    assert_eq!(unmeasured.metrics, None);
}

#[gpui::test]
fn hovering_the_metrics_badge_shows_the_summary_above_it_until_the_pointer_leaves(
    cx: &mut TestAppContext,
) {
    let measured = json!({ "turnMetrics": { "outputTokens": 6500, "cacheHitPercent": 82.4 } });
    let (_, cx) = mount(&settled_turn("settled", measured), cx);
    let badge = cx
        .debug_bounds("turn-metrics-agent:u1")
        .expect("the badge is drawn");
    let copy = cx
        .debug_bounds("turn-copy-agent:u1")
        .expect("the copy button is drawn");
    assert!(copy.right() <= badge.left(), "{copy:?} before {badge:?}");
    assert!(cx.debug_bounds("turn-metrics-popover-agent:u1").is_none());
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_mouse_move(badge.center(), None, Modifiers::none());
    cx.run_until_parked();
    let popover = cx
        .debug_bounds("turn-metrics-popover-agent:u1")
        .expect("hovering opens the summary");
    assert!(
        popover.bottom() <= badge.top(),
        "{popover:?} above {badge:?}"
    );
    cx.simulate_mouse_move(copy.center(), None, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("turn-metrics-popover-agent:u1").is_none());
}

fn worked(state: &str, tail: Value) -> HostSession {
    let mut blocks = vec![
        json!({ "role": "user", "id": "u1", "text": "Fix the theme", "durationMs": 9000,
                "turn": { "runId": "r1", "state": state, "dispatchedAt": 1 } }),
        json!({ "role": "reasoning", "id": "r1", "text": "Where is the theme?" }),
        json!({ "role": "tool", "id": "t1", "title": "Grep", "kind": "search", "status": "completed",
                "preview": { "kind": "search", "query": "ThemeProvider" } }),
        json!({ "role": "tool", "id": "t2", "title": "Read", "kind": "read", "status": "completed",
                "preview": { "kind": "read", "path": "/tmp/p1/src/theme.ts" } }),
        json!({ "role": "assistant", "id": "a1", "text": "Found it; now the fix." }),
        json!({ "role": "tool", "id": "t3", "title": "Edit", "kind": "edit", "status": "completed",
                "preview": { "kind": "write", "path": "/tmp/p1/src/theme.ts" } }),
    ];
    blocks.extend(tail.as_array().expect("tail blocks").iter().cloned());
    session(Value::Array(blocks))
}

#[test]
fn the_running_turn_and_the_last_turn_tick_and_earlier_settled_turns_hold_still() {
    let two = session(json!([
        { "role": "user", "id": "u1", "text": "First", "durationMs": 900,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Done." },
        { "role": "user", "id": "u2", "text": "Second", "durationMs": 900,
          "turn": { "runId": "r2", "state": "settled", "dispatchedAt": 2 } },
        { "role": "assistant", "id": "a2", "text": "Also done." }
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&two);
    let ticking = transcript
        .ticking_statuses()
        .into_iter()
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    assert_eq!(ticking, ["agent:u2"]);
    let mut live = Transcript::default();
    live.sync(&worked("running", json!([])));
    let (id, status) = live
        .ticking_statuses()
        .pop()
        .expect("the running turn ticks");
    assert_eq!(id, "agent:u1");
    assert!(status.live);
}

fn delegated(status: &str, run: Value, detail: Option<&str>) -> HostSession {
    let mut call = json!({ "role": "tool", "id": "g1", "title": "Task: review the change",
        "kind": "task", "status": status, "agentRun": run });
    if let Some(detail) = detail {
        call["detail"] = json!(detail);
    }
    session(json!([
        { "role": "user", "id": "u1", "text": "Review it",
          "turn": { "runId": "r1", "state": "running", "dispatchedAt": 1 } },
        call
    ]))
}

#[test]
fn block_lookup_tracks_same_length_reorders_steers_and_removals() {
    let user = |id: &str| json!({"role":"user","id":id,"text":id,"turn":{"runId":format!("r-{id}"),"state":"settled"}});
    let reply = |id: &str| json!({"role":"assistant","id":id,"text":"Done."});
    let ordered = |transcript: &Transcript, ids: &[&str]| {
        let rows: Vec<_> = ids
            .iter()
            .map(|id| {
                transcript
                    .row_of_block(id)
                    .unwrap_or_else(|| panic!("missing {id}"))
            })
            .collect();
        assert!(
            rows.iter().all(|row| *row < transcript.feed().rows().len()),
            "{ids:?}: {rows:?}"
        );
        assert!(
            rows.windows(2).all(|pair| pair[0] < pair[1]),
            "{ids:?}: {rows:?}"
        );
    };
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        user("u1"),
        reply("a1"),
        user("u2"),
        reply("a2")
    ])));
    ordered(&transcript, &["u1", "a1", "u2", "a2"]);
    transcript.sync(&session(json!([
        user("u2"),
        reply("a2"),
        user("u1"),
        reply("a1")
    ])));
    ordered(&transcript, &["u2", "a2", "u1", "a1"]);
    transcript.sync(&session(json!([
        user("u2"), reply("a2"),
        {"role":"user","id":"steer","text":"A smaller change"}, reply("a3"),
        user("u1"), reply("a1")
    ])));
    ordered(&transcript, &["u2", "a2", "steer", "a3", "u1", "a1"]);
    transcript.sync(&session(json!([user("u2"), reply("a2"), user("u1")])));
    ordered(&transcript, &["u2", "a2", "u1"]);
    for id in ["a1", "a3", "steer"] {
        assert_eq!(transcript.row_of_block(id), None, "{id}");
    }
    transcript.sync(&session(json!([])));
    for id in ["u1", "a1", "u2", "a2"] {
        assert_eq!(transcript.row_of_block(id), None, "{id}");
    }
}
