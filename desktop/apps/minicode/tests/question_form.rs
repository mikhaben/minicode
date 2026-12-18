use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{
    AppContext, ClipboardEntry, ClipboardItem, Context, Entity, ExternalPaths, FileDropEvent,
    Focusable, IntoElement, Modifiers, ParentElement, Render, ScrollDelta, ScrollWheelEvent,
    Styled, TestAppContext, TouchPhase, VisualTestContext, Window, div, point, px,
};
use minicode_app_client::rules::skills::SlashKind;
use minicode_connection::minicode_protocol::sessions::{PendingQuestion, QuestionReply};
use minicode_native::composer::DROP_MISSED;
use minicode_native::question_form::{
    QUESTION_ATTACH, QUESTION_CONTINUE, QUESTION_LIMIT, QUESTION_SKIP, QUESTION_TIMER,
    QuestionForm, QuestionFormEvent, now_ms, reply_without_files,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::popover::AnchorSlot;
use serde_json::{Value, json};

struct Host {
    form: Entity<QuestionForm>,
    events: Vec<QuestionFormEvent>,
    pane: AnchorSlot,
    dock: AnchorSlot,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.pane.probe())
            .child(
                div()
                    .relative()
                    .w(px(560.))
                    .child(self.dock.probe())
                    .child(self.form.clone()),
            )
    }
}

fn prompt(value: Value) -> PendingQuestion {
    serde_json::from_value(value).expect("a pending question")
}

fn spacing(auto_resolve_at: Option<i64>) -> PendingQuestion {
    prompt(json!({
        "requestId": "question-demo", "title": "Sidebar behavior", "autoResolveAt": auto_resolve_at,
        "questions": [
            { "id": "spacing", "prompt": "Which spacing should we use?", "multiSelect": false,
              "allowCustom": true,
              "options": [{ "id": "compact", "label": "Compact" }, { "id": "comfortable", "label": "Comfortable" }] },
            { "id": "checks", "header": "Checks", "prompt": "Which checks run?", "multiSelect": true,
              "allowCustom": false,
              "options": [{ "id": "unit", "label": "Unit" }, { "id": "e2e", "label": "End to end" }] }
        ]
    }))
}

fn mount(
    cx: &mut TestAppContext,
    question: PendingQuestion,
) -> (Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let (pane, dock) = (AnchorSlot::default(), AnchorSlot::default());
    let (host, cx) = cx.add_window_view(|_, cx| {
        let slots = (pane.clone(), dock.clone());
        let form = cx.new(|cx| QuestionForm::new(question, slots.0, slots.1, cx));
        cx.subscribe(&form, |host: &mut Host, _, event, _| {
            host.events.push(event.clone())
        })
        .detach();
        Host {
            form,
            events: Vec::new(),
            pane,
            dock,
        }
    });
    cx.run_until_parked();
    (host, cx)
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    assert!(drawn(cx, selector), "{selector} is not drawn");
    let bounds = cx.debug_bounds(selector).expect("drawn");
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn answers(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<Value> {
    host.read_with(cx, |host, _| {
        host.events
            .iter()
            .filter_map(|event| match event {
                QuestionFormEvent::Answer(answer) => {
                    serde_json::to_value(reply_without_files(answer)?).ok()
                }
                QuestionFormEvent::KeepOpen | QuestionFormEvent::OpenPhoto(_) => None,
            })
            .collect()
    })
}

fn keep_opens(host: &Entity<Host>, cx: &mut VisualTestContext) -> usize {
    host.read_with(cx, |host, _| {
        host.events
            .iter()
            .filter(|event| matches!(event, QuestionFormEvent::KeepOpen))
            .count()
    })
}

fn step(host: &Entity<Host>, cx: &mut VisualTestContext) -> usize {
    host.read_with(cx, |host, cx| host.form.read(cx).pages().step)
}

#[gpui::test]
fn continue_waits_for_an_answer_then_each_page_leads_to_one_reply(cx: &mut TestAppContext) {
    let (host, cx) = mount(cx, spacing(None));
    click(cx, QUESTION_CONTINUE);
    assert_eq!(step(&host, cx), 0, "an unanswered page does not continue");
    click(cx, "question-option-comfortable");
    click(cx, QUESTION_CONTINUE);
    assert_eq!(step(&host, cx), 1, "the answered page moves on");
    assert!(drawn(cx, "question-back"), "a later page offers Back");
    click(cx, "question-option-unit");
    click(cx, "question-option-e2e");
    click(cx, QUESTION_CONTINUE);
    let replies = answers(&host, cx);
    assert_eq!(replies.len(), 1, "the last page answers once: {replies:?}");
    let reply: QuestionReply = serde_json::from_value(replies[0].clone()).expect("a reply");
    let reply = serde_json::to_value(&reply).expect("json");
    assert!(reply.to_string().contains("comfortable"), "{reply}");
    assert!(reply.to_string().contains("e2e"), "{reply}");
}

#[gpui::test]
fn skip_moves_on_without_answering_and_back_returns(cx: &mut TestAppContext) {
    let (host, cx) = mount(cx, spacing(None));
    click(cx, QUESTION_SKIP);
    assert_eq!(step(&host, cx), 1);
    click(cx, "question-back");
    assert_eq!(step(&host, cx), 0);
    assert!(answers(&host, cx).is_empty());
}

#[gpui::test]
fn the_keyboard_picks_by_number_and_moves_the_highlight_with_wrap(cx: &mut TestAppContext) {
    let (host, cx) = mount(cx, spacing(None));
    let form = host.read_with(cx, |host, _| host.form.clone());
    click(cx, "question-option-compact");
    cx.simulate_keystrokes("2");
    let chosen = form.read_with(cx, |form, _| form.pages().answers.get("spacing").cloned());
    assert_eq!(
        chosen,
        Some(vec!["comfortable".to_owned()]),
        "2 picks the second option"
    );
    cx.simulate_keystrokes("down enter");
    let field = form.read_with(cx, |form, cx| form.focus_handle(cx));
    assert!(
        cx.update(|window, cx| field.contains_focused(window, cx)),
        "the highlight moved to Other, and choosing it opens its field"
    );
}

#[gpui::test]
fn other_takes_a_written_answer_and_the_limit_blocks_continue(cx: &mut TestAppContext) {
    let (host, cx) = mount(cx, spacing(None));
    click(cx, "question-option-__custom__");
    cx.simulate_input("Tighter rows");
    let written = host.read_with(cx, |host, cx| {
        host.form.read(cx).pages().custom.get("spacing").cloned()
    });
    assert_eq!(written.as_deref(), Some("Tighter rows"));
    assert!(!drawn(cx, QUESTION_LIMIT));
    let field = host.read_with(cx, |host, cx| host.form.read(cx).other_answer().clone());
    field.update(cx, |field, cx| field.set_text("x".repeat(10_000), cx));
    cx.simulate_input("x");
    assert!(
        drawn(cx, QUESTION_LIMIT),
        "past 10,000 characters it says so"
    );
    click(cx, QUESTION_CONTINUE);
    assert_eq!(step(&host, cx), 0, "an over-long answer cannot continue");
}

#[gpui::test]
fn a_question_that_resolves_by_itself_counts_down_and_any_touch_keeps_it_open(
    cx: &mut TestAppContext,
) {
    let (host, cx) = mount(cx, spacing(Some(now_ms() + 30_000)));
    assert!(drawn(cx, QUESTION_TIMER));
    click(cx, "question-option-compact");
    assert!(keep_opens(&host, cx) > 0, "touching the card keeps it open");
}

#[gpui::test]
fn a_question_without_a_deadline_shows_no_timer_and_asks_nothing_to_stay(cx: &mut TestAppContext) {
    let (host, cx) = mount(cx, spacing(None));
    assert!(!drawn(cx, QUESTION_TIMER));
    click(cx, "question-option-compact");
    assert_eq!(keep_opens(&host, cx), 0);
}

fn file_in(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, "notes").expect("a temp file");
    path
}

fn files(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<String> {
    host.read_with(cx, |host, cx| {
        host.form
            .read(cx)
            .pages()
            .files
            .get("spacing")
            .map(|files| files.iter().map(|file| file.name.clone()).collect())
            .unwrap_or_default()
    })
}

#[gpui::test]
fn attach_picks_files_for_other_and_files_alone_answer_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let picked = file_in(&dir, "notes.txt");
    let (host, cx) = mount(cx, spacing(None));
    click(cx, "question-option-__custom__");
    click(cx, QUESTION_ATTACH);
    assert!(cx.did_prompt_for_paths(), "Attach opens the file picker");
    cx.simulate_path_prompt_response(|_| Some(vec![picked]));
    cx.run_until_parked();
    assert_eq!(files(&host, cx), ["notes.txt"]);
    assert!(
        drawn(cx, "composer-file-notes.txt"),
        "the picked file shows as a chip"
    );
    click(cx, QUESTION_CONTINUE);
    assert_eq!(
        step(&host, cx),
        1,
        "a file with no text still answers Other"
    );
}

#[gpui::test]
fn pasted_files_attach_to_other_and_a_chip_removes_its_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let pasted = file_in(&dir, "pasted.txt");
    let (host, cx) = mount(cx, spacing(None));
    click(cx, "question-option-__custom__");
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![pasted].into(),
        ))],
    });
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(files(&host, cx), ["pasted.txt"], "a pasted file attaches");
    let typed = host.read_with(cx, |host, cx| {
        host.form.read(cx).other_answer().read(cx).text().to_owned()
    });
    assert_eq!(typed, "", "a file paste types nothing");
    click(cx, "composer-remove-pasted.txt");
    assert!(
        files(&host, cx).is_empty(),
        "the chip's remove drops the file"
    );
}

#[gpui::test]
fn files_stay_listed_under_other_after_another_option_is_chosen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let picked = file_in(&dir, "kept.txt");
    let (host, cx) = mount(cx, spacing(None));
    click(cx, "question-option-__custom__");
    host.update(cx, |host, cx| {
        host.form.update(cx, |form, cx| {
            form.attach(minicode_ui::draft_files::from_paths(&[picked]), cx)
        })
    });
    click(cx, "question-option-compact");
    assert!(
        drawn(cx, "composer-file-kept.txt"),
        "the closed Other still lists its file"
    );
    assert!(
        !drawn(cx, "composer-remove-kept.txt"),
        "a kept file is shown, not edited"
    );
}

#[gpui::test]
fn a_drop_on_other_attaches_and_a_drop_of_missing_files_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let (host, cx) = mount(cx, spacing(None));
    click(cx, "question-option-__custom__");
    assert!(drawn(cx, "composer-drop"));
    let zone = cx
        .debug_bounds("composer-drop")
        .expect("the drop zone")
        .center();
    let drop = |paths: Vec<PathBuf>, cx: &mut VisualTestContext| {
        cx.simulate_event(FileDropEvent::Entered {
            position: zone,
            paths: ExternalPaths(paths.into()),
        });
        cx.simulate_event(FileDropEvent::Submit { position: zone });
        cx.run_until_parked();
    };
    drop(vec![file_in(&dir, "dropped.txt")], cx);
    assert_eq!(files(&host, cx), ["dropped.txt"]);
    drop(vec![dir.path().join("gone.txt")], cx);
    let notice = host.read_with(cx, |host, cx| {
        host.form.read(cx).file_notice().map(str::to_owned)
    });
    assert_eq!(notice.as_deref(), Some(DROP_MISSED));
}

#[gpui::test]
fn other_marks_the_sessions_slash_names_and_mentions(cx: &mut TestAppContext) {
    let (host, cx) = mount(cx, spacing(None));
    host.update(cx, |host, cx| {
        host.form.update(cx, |form, cx| {
            form.set_vocabulary(
                HashMap::from([("review".to_owned(), SlashKind::Skill)]),
                HashSet::from(["main.rs".to_owned()]),
                cx,
            )
        })
    });
    click(cx, "question-option-__custom__");
    cx.simulate_input("/review @main.rs");
    let marked = host.read_with(cx, |host, cx| {
        host.form
            .read(cx)
            .other_answer()
            .read(cx)
            .highlights()
            .iter()
            .map(|highlight| highlight.range.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        marked,
        [0..7, 8..16],
        "the skill and the mention are marked"
    );
}

#[gpui::test]
fn a_long_list_fades_only_the_edges_that_hide_options(cx: &mut TestAppContext) {
    let options: Vec<Value> = (0..60)
        .map(|n| json!({ "id": format!("o{n}"), "label": format!("Option {n}") }))
        .collect();
    let (host, cx) = mount(
        cx,
        prompt(json!({
            "requestId": "long", "questions": [{ "id": "many", "prompt": "Which one?",
            "multiSelect": false, "allowCustom": false, "options": options }]
        })),
    );
    let edges = |cx: &mut VisualTestContext| {
        let mut last = None;
        for _ in 0..10 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let now = (
                cx.debug_bounds("question-form"),
                host.read_with(cx, |host, cx| host.form.read(cx).scroll_edges()),
            );
            if last == Some(now) {
                return now.1;
            }
            last = Some(now);
        }
        panic!("the card's cap and fades never settle: {last:?}");
    };
    assert_eq!(edges(cx), (false, true), "options wait below the cap");
    let list = cx
        .debug_bounds("question-option-o0")
        .expect("the first option")
        .center();
    cx.simulate_event(ScrollWheelEvent {
        position: list,
        delta: ScrollDelta::Pixels(point(px(0.), px(-100_000.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    cx.run_until_parked();
    assert_eq!(edges(cx), (true, false), "at the end only the top fades");
}

#[gpui::test]
fn a_growing_other_answer_scrolls_until_its_bottom_shows(cx: &mut TestAppContext) {
    let options: Vec<Value> = (0..60)
        .map(|n| json!({ "id": format!("o{n}"), "label": format!("Option {n}") }))
        .collect();
    let (host, cx) = mount(
        cx,
        prompt(json!({
            "requestId": "long-other", "questions": [{ "id": "many", "prompt": "Which one?",
            "multiSelect": false, "allowCustom": true, "options": options }]
        })),
    );
    let settle = |cx: &mut VisualTestContext| {
        let mut last = None;
        for _ in 0..10 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let now = (
                cx.debug_bounds("question-options"),
                cx.debug_bounds("question-option-__custom__"),
                cx.debug_bounds("question-other-field"),
            );
            if last == Some(now) {
                return;
            }
            last = Some(now);
        }
        panic!("the list never settles: {last:?}");
    };
    settle(cx);
    click(cx, "question-option-o0");
    cx.simulate_keystrokes("end");
    settle(cx);
    let list = cx
        .debug_bounds("question-options")
        .expect("the options list");
    let other = cx
        .debug_bounds("question-option-__custom__")
        .expect("Other, highlighted by End");
    assert!(
        other.bottom() <= list.bottom() + px(1.),
        "End scrolls Other into view: {other:?} in {list:?}"
    );
    cx.simulate_keystrokes("enter");
    let field = host.read_with(cx, |host, cx| host.form.read(cx).other_answer().clone());
    field.update(cx, |field, cx| field.set_text("line\n".repeat(8), cx));
    cx.simulate_input("x");
    settle(cx);
    let list = cx
        .debug_bounds("question-options")
        .expect("the options list");
    let answer = cx
        .debug_bounds("question-other-field")
        .expect("Other's answer field");
    assert!(
        answer.bottom() <= list.bottom() + px(1.),
        "the grown answer's bottom shows: {answer:?} in {list:?}"
    );
}

#[gpui::test]
fn collapse_chevron_folds_question_to_compact_row_and_preserves_draft(cx: &mut TestAppContext) {
    let (host, cx) = mount(cx, spacing(None));
    click(cx, "question-option-__custom__");
    cx.simulate_input("Keep the draft across collapse");
    let field = host.read_with(cx, |host, cx| host.form.read(cx).other_answer().clone());
    cx.run_until_parked();
    let expanded = cx
        .debug_bounds("question-form")
        .expect("expanded question card");
    assert!(
        drawn(cx, "question-collapse"),
        "question card header must offer a collapse chevron"
    );
    click(cx, "question-collapse");
    assert!(
        !drawn(cx, "question-options"),
        "collapsing hides the option list"
    );
    assert!(
        !drawn(cx, QUESTION_CONTINUE),
        "collapsing hides the footer actions"
    );
    let compact = cx
        .debug_bounds("question-form")
        .expect("compact yellow question row");
    assert!(
        compact.size.height < expanded.size.height * 0.5 && compact.size.height <= px(52.),
        "collapsed question must be a single compact row: compact={compact:?} expanded={expanded:?}"
    );
    click(cx, "question-collapse");
    assert!(
        drawn(cx, "question-options"),
        "expanding restores the full question form"
    );
    assert_eq!(
        field.read_with(cx, |field, _| field.text().to_owned()),
        "Keep the draft across collapse",
        "expanding preserves the typed draft"
    );
    assert!(
        answers(&host, cx).is_empty(),
        "collapsing never auto-answers"
    );
}
