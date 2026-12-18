use super::*;
use crate::link_preview::GithubPreview;
use crate::settings::flow_tests::{Fixture, until};
use gpui::AppContext;

const PR: &str = "https://github.com/minicode/minicode/pull/42";

#[gpui::test]
fn a_bare_pull_request_in_prose_gets_the_existing_status_badge(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (transcript, previews) = linked(
        json!([
            { "role": "user", "id": "u1", "text": "Where is it?" },
            { "role": "assistant", "id": "a1", "text": format!("{PR}.") }
        ]),
        &fixture,
        cx,
    );
    assert_eq!(
        previews.len(),
        1,
        "bare prose URLs must load the same GitHub reference as Markdown links"
    );
    let (_, cx) = mount_transcript(transcript, cx);
    until(cx, "bare link status", |cx| {
        previews[0].read(cx).link_status().is_some()
    });
    redraw(cx);
    assert!(cx.debug_bounds("markdown-link-forge").is_some());
    assert!(cx.debug_bounds("markdown-link-status-open").is_some());
}

fn linked(
    blocks: Value,
    fixture: &Fixture,
    cx: &mut TestAppContext,
) -> (Transcript, Vec<Entity<GithubPreview>>) {
    let mut transcript = Transcript::default();
    transcript.sync(&session(blocks));
    let previews = transcript
        .unloaded_links()
        .into_iter()
        .map(|url| {
            let item = minicode_display::github::parse_github_work_item_url(&url)
                .expect("a GitHub work item");
            let reads = transcript.status_reads();
            let preview = cx.new(|cx| {
                GithubPreview::new(item, "/tmp/p1".into(), fixture.machine.clone(), reads, cx)
            });
            transcript.set_github_link(url, preview.clone());
            preview
        })
        .collect();
    (transcript, previews)
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn a_pull_request_linked_in_a_reply_shows_its_status_badge_without_a_hover(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (transcript, previews) = linked(
        json!([
            { "role": "user", "id": "u1", "text": "Where is it?" },
            { "role": "assistant", "id": "a1", "text": format!("Opened [PR #42]({PR}).") }
        ]),
        &fixture,
        cx,
    );
    assert_eq!(previews.len(), 1, "the reply's GitHub link gets a preview");
    let (_, cx) = mount_transcript(transcript, cx);
    assert!(
        cx.debug_bounds("markdown-link-forge").is_some(),
        "the GitHub mark draws before the status is known"
    );
    until(cx, "the status read resolves without a hover", |cx| {
        previews[0].read(cx).link_status().is_some()
    });
    redraw(cx);
    let badge = cx
        .debug_bounds("markdown-link-status-open")
        .expect("the open pull request's badge");
    let mark = cx.debug_bounds("markdown-link-forge").expect("the mark");
    assert!(
        badge.right() > mark.right() && badge.bottom() > mark.bottom(),
        "the badge sits on the mark's bottom-right corner: {badge:?} {mark:?}"
    );
}

#[gpui::test]
fn one_pull_request_linked_from_a_message_and_twice_in_a_reply_is_read_once(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let before = fixture.calls("inbox.item").len();
    let (transcript, previews) = linked(
        json!([
            { "role": "user", "id": "u1", "text": format!("Check {PR}") },
            { "role": "assistant", "id": "a1",
              "text": format!("See [PR #42]({PR}).\n\nThe same [pull request]({PR}) again.") }
        ]),
        &fixture,
        cx,
    );
    assert_eq!(previews.len(), 1, "one preview per URL");
    let (_, cx) = mount_transcript(transcript, cx);
    until(cx, "the shared status resolves", |cx| {
        previews[0].read(cx).link_status().is_some()
    });
    redraw(cx);
    redraw(cx);
    assert_eq!(fixture.calls("inbox.item").len() - before, 1);
}
