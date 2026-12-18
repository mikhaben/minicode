use super::*;

fn mention(id: &str, name: &str) -> AutomationMention {
    AutomationMention {
        id: id.into(),
        name: name.into(),
    }
}

#[test]
fn a_sent_mention_carries_the_name_for_the_harness_and_the_id_for_the_app() {
    let text = automation_mention_text(&mention("a1", "Nightly triage"));
    assert_eq!(text, "[@@Nightly triage](automation:a1)");
    assert_eq!(
        automation_mention_parts(&format!("Why did {text} fail?")),
        [
            MentionPart::Text("Why did ".into()),
            MentionPart::Automation(mention("a1", "Nightly triage")),
            MentionPart::Text(" fail?".into()),
        ]
    );
}

#[test]
fn a_name_with_brackets_survives_the_round_trip() {
    let odd = mention("b-2", r"Deploy [prod] \ nightly");
    let text = automation_mention_text(&odd);
    assert_eq!(
        automation_mention_parts(&text),
        [MentionPart::Automation(odd)]
    );
}

#[test]
fn text_that_only_looks_like_a_mention_stays_text() {
    for text in [
        "[@@Name](https://example.com)",
        "[@@Name](automation:)",
        "[@@](automation:a1)",
        "[@@Name\n](automation:a1)",
        "@@Name",
    ] {
        assert_eq!(
            automation_mention_parts(text),
            [MentionPart::Text(text.into())],
            "{text}"
        );
    }
}

#[test]
fn readable_text_and_the_mentioned_ids_come_from_the_same_parts() {
    let a = automation_mention_text(&mention("a1", "Nightly triage"));
    let b = automation_mention_text(&mention("b2", "Morning brief"));
    let text = format!("{a} then {b} and {a}");
    assert_eq!(
        readable_text(&text),
        "Nightly triage then Morning brief and Nightly triage"
    );
    assert_eq!(mentioned_automations(&text), ["a1", "b2"]);
}

#[test]
fn the_composer_shows_the_name_and_sends_the_one_picked() {
    let picks = [mention("a1", "Release"), mention("a2", "Release")];
    let sent = format!(
        "{} vs {}",
        automation_mention_text(&picks[1]),
        automation_mention_text(&picks[0])
    );
    let (shown, restored) = composer_text(&sent);
    assert_eq!(shown, "@@Release vs @@Release");
    assert_eq!(restored, [picks[1].clone(), picks[0].clone()]);
    assert_eq!(outgoing_text(&shown, &restored), sent);
}

#[test]
fn an_edited_name_is_no_longer_a_mention() {
    let picks = [mention("a1", "Nightly triage")];
    assert_eq!(
        automation_spans("see @@Nightly triage now", &picks),
        [(4..20, 0)]
    );
    assert!(automation_spans("see @@Nightly tri now", &picks).is_empty());
    assert!(automation_spans("see @@Nightly triages", &picks).is_empty());
    assert!(automation_spans("mail@@Nightly triage", &picks).is_empty());
    assert_eq!(
        outgoing_text("see @@Nightly tri", &picks),
        "see @@Nightly tri"
    );
}

#[test]
fn the_longest_picked_name_wins_and_offsets_count_utf16() {
    let picks = [mention("a", "Daily"), mention("b", "Daily run")];
    assert_eq!(automation_spans("😀 @@Daily run", &picks), [(3..14, 1)]);
}

#[test]
fn double_at_opens_the_automation_picker_and_spaces_belong_to_the_query() {
    let token = |start, end, query: &str| {
        Some(Token {
            start,
            end,
            query: query.into(),
        })
    };
    assert_eq!(automation_token_at("Why did @@", 10), token(8, 10, ""));
    assert_eq!(
        automation_token_at("Why did @@night tri", 19),
        token(8, 19, "night tri")
    );
    assert_eq!(automation_token_at("mail@@x", 7), None);
    assert_eq!(automation_token_at("@@a\nb", 5), None);
    assert_eq!(automation_token_at("@@a@b", 5), None);
    assert_eq!(automation_token_at("@x", 2), None);
}

#[test]
fn picking_replaces_the_typed_query_and_leaves_one_space() {
    let token = Token {
        start: 8,
        end: 13,
        query: "nig".into(),
    };
    assert_eq!(
        pick_automation("Why did @@nig", &token, "Nightly triage"),
        ("Why did @@Nightly triage ".into(), 25)
    );
}

#[test]
fn ranking_keeps_list_order_and_matches_anywhere_in_the_name() {
    let rows = ["Morning PR digest", "Merged PRs changelog", "Weekly report"];
    let ranked = rank_automations(&rows, |row| row, "re");
    assert_eq!(ranked, [&"Weekly report"]);
    let ranked = rank_automations(&rows, |row| row, " pr ");
    assert_eq!(ranked, [&"Morning PR digest", &"Merged PRs changelog"]);
}
