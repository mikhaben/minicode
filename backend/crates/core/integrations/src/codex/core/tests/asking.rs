use super::*;

pub(super) fn question(id: i64, blocking: bool) -> (RpcId, Value) {
    let params = json!({"threadId": THREAD, "turnId": "turn_1", "isBlocking": blocking,
            "questions": [{"id": format!("q{id}"), "question": format!("q{id}"), "isOther": true, "options": null}]});
    (RpcId::Num(id), params)
}

pub(super) fn ask(core: &mut Core, id: i64, blocking: bool) -> Vec<HarnessEvent> {
    let (rpc, params) = question(id, blocking);
    let mut fx = Effects::default();
    core.request(rpc, "item/tool/requestUserInput", params, &mut fx);
    events(signals(fx))
}

pub(super) fn asked(events: &[HarnessEvent]) -> Vec<(&str, Option<i64>)> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::QuestionAsked {
                request_id,
                auto_resolve_at,
                ..
            } => Some((request_id.0.as_str(), *auto_resolve_at)),
            _ => None,
        })
        .collect()
}

#[test]
pub(super) fn concurrent_questions_are_shown_one_at_a_time() {
    let mut core = running();
    let mut seen = ask(&mut core, 91, true);
    seen.extend(ask(&mut core, 92, true));
    assert_eq!(asked(&seen), [("91", None)]);
    let answer = UserQuestionReply::Answered {
        answers: Default::default(),
        custom: [("q91".to_owned(), "first answer".to_owned())].into(),
    };
    let wrong = core.answer_question(&RequestId("92".into()), &answer);
    assert!(
        matches!(wrong, Err(HarnessError::Protocol { .. })),
        "{wrong:?}"
    );
    let (rpc, response) = core
        .answer_question(&RequestId("91".into()), &answer)
        .expect("the shown question");
    assert_eq!(rpc, RpcId::Num(91));
    assert_eq!(
        response,
        json!({"answers": {"q91": {"answers": ["first answer"]}}})
    );
    let after = events(core.take_outbox());
    assert_eq!(
        after[0],
        HarnessEvent::QuestionResolved {
            request_id: RequestId("91".into()),
            decision: QuestionDecision::Answered,
        }
    );
    assert_eq!(asked(&after), [("92", None)]);
}

#[test]
pub(super) fn a_queued_timed_question_starts_its_deadline_when_shown() {
    let mut core = running();
    let mut seen = ask(&mut core, 91, false);
    seen.extend(ask(&mut core, 92, false));
    assert!(matches!(asked(&seen)[..], [("91", Some(_))]), "{seen:?}");
    let shown_at = core.deadline().expect("a deadline");
    let mut fx = Effects::default();
    core.tick(shown_at - Duration::from_millis(1), &mut fx);
    assert!(fx.out.is_empty() && fx.writes.is_empty());
    core.tick(shown_at, &mut fx);
    let answered: Vec<(&RpcId, &Value)> = fx
        .writes
        .iter()
        .filter_map(|write| match write {
            Write::Respond(id, value) => Some((id, value)),
            Write::Error(..) => None,
        })
        .collect();
    assert_eq!(answered, [(&RpcId::Num(91), &json!({"answers": {}}))]);
    let seen = events(signals(fx));
    assert_eq!(
        seen[0],
        HarnessEvent::QuestionResolved {
            request_id: RequestId("91".into()),
            decision: QuestionDecision::Skipped,
        }
    );
    assert!(matches!(asked(&seen)[..], [("92", Some(_))]), "{seen:?}");
    assert!(core.deadline().expect("the next deadline") > shown_at);
}

#[test]
pub(super) fn a_timed_question_counts_down_codexs_own_wait() {
    let mut core = running();
    let (rpc, mut params) = question(91, false);
    params["autoResolutionMs"] = json!(30_000);
    let before = Instant::now();
    let mut fx = Effects::default();
    core.request(rpc, "item/tool/requestUserInput", params, &mut fx);
    let wait = Duration::from_secs(30);
    let at = core.deadline().expect("a deadline");
    assert!(at >= before + wait && at <= Instant::now() + wait, "{at:?}");
    let mut core = running();
    let before = Instant::now();
    ask(&mut core, 92, false);
    assert!(core.deadline().expect("a deadline") >= before + BOUND);
}
