use super::*;

#[test]
pub(super) fn requests_ask_unless_the_choice_answers() {
    let ask = |mode: RuntimeMode, session: &str| {
        let mut stream = Stream::new("session_1");
        let mut out = accepted(&mut stream, Settings { mode, ..settings() });
        feed(
            &mut stream,
            vec![
                (
                    "session.created",
                    json!({"info": {"id": "session_child", "parentID": "session_1"}}),
                ),
                (
                    "session.created",
                    json!({"info": {"id": "session_grandchild", "parentID": "session_child"}}),
                ),
                (
                    "permission.asked",
                    json!({"id": "permission_child", "sessionID": session,
                        "permission": "external_directory", "patterns": ["/home/user/*"],
                        "metadata": {"filepath": "/home/user/.gitconfig"},
                        "tool": {"messageID": "message_child", "callID": "call_permission_child"}}),
                ),
            ],
            &mut out,
        );
        (stream, out)
    };
    let full = ask(RuntimeMode::FullAccess, "session_1").1;
    assert_eq!(full.replies, [("permission_child".to_owned(), "once")]);
    for session in ["session_1", "session_child", "session_grandchild"] {
        let (mut stream, mut out) = ask(RuntimeMode::Supervised, session);
        assert!(out.replies.is_empty());
        let shown = events(&out);
        assert!(
            matches!(&shown[0], HarnessEvent::ToolUpdated { call_id, kind, .. }
                    if call_id == "call_permission_child" && kind.as_deref() == Some("external_directory")),
            "{shown:?}"
        );
        let HarnessEvent::ApprovalRequested {
            request_id,
            title,
            kind,
            call_id,
            ..
        } = &shown[1]
        else {
            panic!("{shown:?}");
        };
        assert_eq!(kind.as_deref(), Some("external_directory"));
        assert_eq!(call_id.as_deref(), Some("call_permission_child"));
        assert!(title.contains("/home/user"), "{title}");
        assert_eq!(
            stream.resolve_approval(&request_id.0, false, &mut out),
            Ok("reject")
        );
        assert!(
            stream
                .resolve_approval(&request_id.0, true, &mut out)
                .is_err()
        );
    }
}

#[test]
pub(super) fn repeated_requests_ask_once_and_concurrent_ones_stay_distinct() {
    let mut stream = Stream::new("session_1");
    let mut out = accepted(&mut stream, settings());
    let ask = |session: &str, id: &str| {
        (
            "permission.asked",
            json!({"id": id, "sessionID": session, "permission": "bash", "patterns": ["ls"]}),
        )
    };
    feed(
        &mut stream,
        vec![
            (
                "session.created",
                json!({"info": {"id": "session_child", "parentID": "session_1"}}),
            ),
            (
                "session.updated",
                json!({"info": {"id": "session_sibling", "parentID": "session_1"}}),
            ),
            ask("session_child", "permission_a"),
            ask("session_sibling", "permission_b"),
            ask("session_child", "permission_a"),
        ],
        &mut out,
    );
    let asked: Vec<String> = events(&out)
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ApprovalRequested { request_id, .. } => Some(request_id.0.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(asked, ["permission_a", "permission_b"]);
}

#[test]
pub(super) fn simultaneous_questions_are_shown_one_at_a_time() {
    let mut stream = Stream::new("session_1");
    let mut out = accepted(&mut stream, settings());
    for id in ["child_a", "child_b"] {
        feed(
            &mut stream,
            vec![
                (
                    "session.created",
                    json!({"info": {"id": id, "parentID": "session_1"}}),
                ),
                (
                    "question.asked",
                    json!({"id": format!("question_{id}"), "sessionID": id,
                        "questions": [{"question": format!("Question from {id}"), "options": [{"label": "Proceed"}]}]}),
                ),
            ],
            &mut out,
        );
    }
    let asked = |out: &Out| -> Vec<String> {
        events(out)
            .iter()
            .filter_map(|event| match event {
                HarnessEvent::QuestionAsked { questions, .. } => Some(questions[0].prompt.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(asked(&out), ["Question from child_a"]);
    stream
        .resolve_question("question_child_a", &UserQuestionReply::Skipped, &mut out)
        .expect("waiting");
    assert_eq!(
        asked(&out),
        ["Question from child_a", "Question from child_b"]
    );
}

#[test]
pub(super) fn a_question_names_its_tool_call() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    feed(
        &mut stream,
        vec![(
            "question.asked",
            json!({"id": "frm", "sessionID": "s", "callID": "s:call_q",
                "questions": [{"id": "q0", "prompt": "Pick a color:"}]}),
        )],
        &mut out,
    );
    let shown = events(&out);
    let [HarnessEvent::QuestionAsked { call_id, .. }] = shown.as_slice() else {
        panic!("{:?}", out.signals);
    };
    assert_eq!(call_id.as_deref(), Some("s:call_q"));
}
