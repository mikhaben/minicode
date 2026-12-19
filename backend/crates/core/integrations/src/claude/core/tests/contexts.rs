use super::*;

pub(super) fn opus_turn(core: &mut Core, now: Instant) -> (Vec<HarnessSignal>, String) {
    let mut fx = Effects::default();
    let state =
        |state: &str| json!({"type":"system","subtype":"session_state_changed","state":state});
    core.line(&state("running"), now, &mut fx);
    core.line(
            &json!({"type":"system","subtype":"init","session_id":"sess_1","model":"claude-opus-5-5[1m]"}),
            now,
            &mut fx,
        );
    core.line(
        &json!({"type":"assistant","session_id":"sess_1","message":{"id":"msg_1",
            "model":"claude-opus-5-5","content":[{"type":"text","text":"Done."}],
            "usage":{"input_tokens":41000}}}),
        now,
        &mut fx,
    );
    core.line(
        &json!({"type":"result","subtype":"success","is_error":false,"session_id":"sess_1",
            "usage":{"input_tokens":41000,"output_tokens":10},
            "modelUsage":{"claude-opus-5-5[1m]":{"contextWindow":1000000},
                          "claude-haiku-4-5":{"contextWindow":200000}}}),
        now,
        &mut fx,
    );
    let [_, request] = fx.writes.as_slice() else {
        panic!(
            "one request at init and one after the result: {:?}",
            fx.writes
        );
    };
    assert_eq!(
        request["request"],
        json!({"subtype":"get_context_usage","detail":"summary"})
    );
    let id = request["request_id"]
        .as_str()
        .expect("request id")
        .to_owned();
    core.line(&state("idle"), now, &mut fx);
    (fx.signals, id)
}

pub(super) fn contexts(signals: &[HarnessSignal]) -> Vec<(Option<u64>, Option<u64>)> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::Context { used, window }) => Some((*used, *window)),
            _ => None,
        })
        .collect()
}

pub(super) fn answer(id: &str, response: Value) -> Value {
    json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":response}})
}

#[test]
pub(super) fn the_clis_context_report_sets_the_window_even_after_the_turn_settled() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let start = core.ask_context(None).expect("a request");
    let start = start["request_id"].as_str().expect("id").to_owned();
    let mut fx = Effects::default();
    core.line(
        &answer(&start, json!({"totalTokens":20000,"rawMaxTokens":500000})),
        now,
        &mut fx,
    );
    assert_eq!(contexts(&fx.signals), [(Some(20_000), Some(500_000))]);
    let (signals, id) = opus_turn(&mut core, now);
    assert_eq!(
        contexts(&signals),
        [(Some(41_000), None), (Some(41_010), None)]
    );
    assert!(!core.settle.is_active(), "{signals:?}");
    let mut fx = Effects::default();
    core.line(
        &answer(
            &id,
            json!({"totalTokens":45900,"maxTokens":500000,"rawMaxTokens":500000,
                "autocompactSource":"settings","model":"claude-opus-5-5[1m]"}),
        ),
        now,
        &mut fx,
    );
    assert_eq!(contexts(&fx.signals), [(Some(45_900), Some(500_000))]);
}

#[test]
pub(super) fn the_window_is_asked_once_the_cli_names_the_turns_model() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let mut asked = |model: &str| {
        let mut fx = Effects::default();
        core.line(
            &json!({"type":"system","subtype":"init","session_id":"sess_1","model":model}),
            now,
            &mut fx,
        );
        fx.writes
    };
    let first = asked("claude-opus-5-5");
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0]["request"]["subtype"], "get_context_usage");
    assert!(asked("claude-opus-5-5").is_empty());
    assert_eq!(asked("claude-sonnet-5").len(), 1);
}

#[test]
pub(super) fn without_a_report_the_result_shows_the_main_models_window() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let (signals, id) = opus_turn(&mut core, now);
    assert_eq!(
        contexts(&signals),
        [(Some(41_000), None), (Some(41_010), Some(1_000_000))]
    );
    let mut fx = Effects::default();
    core.line(
        &json!({"type":"control_response","response":{"subtype":"error","request_id":id,
            "error":"Unsupported control request subtype: get_context_usage"}}),
        now,
        &mut fx,
    );
    assert!(contexts(&fx.signals).is_empty(), "{:?}", fx.signals);

    let mut core = running("sess_1");
    let mut fx = Effects::default();
    core.line(
        &json!({"type":"system","subtype":"init","session_id":"sess_1","model":"claude-sonnet-5"}),
        now,
        &mut fx,
    );
    core.line(
        &json!({"type":"result","subtype":"success","is_error":false,"session_id":"sess_1",
            "usage":{"input_tokens":900},
            "modelUsage":{"claude-sonnet-5":{"contextWindow":200000},
                          "claude-opus-5-5":{"contextWindow":1000000}}}),
        now,
        &mut fx,
    );
    assert_eq!(contexts(&fx.signals), [(Some(900), Some(200_000))]);
}

#[test]
pub(super) fn a_refused_report_after_an_earlier_one_falls_back_to_the_results_window() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let start = core.ask_context(None).expect("a request");
    let start = start["request_id"].as_str().expect("id").to_owned();
    core.line(
        &answer(&start, json!({"totalTokens":20000,"rawMaxTokens":500000})),
        now,
        &mut Effects::default(),
    );
    let (_, id) = opus_turn(&mut core, now);
    let mut fx = Effects::default();
    core.line(
            &json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":"busy"}}),
            now,
            &mut fx,
        );
    assert_eq!(contexts(&fx.signals), [(None, Some(1_000_000))]);
}

#[test]
pub(super) fn a_superseded_or_outrun_report_keeps_only_what_still_holds() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let mut fx = Effects::default();
    core.line(
        &json!({"type":"system","subtype":"compact_boundary","session_id":"sess_1"}),
        now,
        &mut fx,
    );
    let first = fx.writes[0]["request_id"].as_str().expect("id").to_owned();
    core.line(
        &json!({"type":"assistant","session_id":"sess_1","message":{"id":"msg_1",
            "model":"claude-sonnet-5","content":[],"usage":{"input_tokens":30000}}}),
        now,
        &mut fx,
    );
    let mut fx = Effects::default();
    core.line(
        &answer(&first, json!({"totalTokens":20000,"rawMaxTokens":200000})),
        now,
        &mut fx,
    );
    assert_eq!(contexts(&fx.signals), [(None, Some(200_000))]);

    let mut fx = Effects::default();
    core.line(
        &json!({"type":"system","subtype":"compact_boundary","session_id":"sess_1"}),
        now,
        &mut fx,
    );
    let older = fx.writes[0]["request_id"].as_str().expect("id").to_owned();
    core.line(
        &json!({"type":"result","subtype":"success","is_error":false,"session_id":"sess_1",
            "usage":{"input_tokens":31000}}),
        now,
        &mut fx,
    );
    let newer = fx.writes[1]["request_id"].as_str().expect("id").to_owned();
    let mut fx = Effects::default();
    core.line(
        &answer(&older, json!({"totalTokens":20000,"rawMaxTokens":200000})),
        now,
        &mut fx,
    );
    assert!(contexts(&fx.signals).is_empty(), "{:?}", fx.signals);
    core.line(
        &answer(&newer, json!({"totalTokens":31500,"rawMaxTokens":200000})),
        now,
        &mut fx,
    );
    assert_eq!(contexts(&fx.signals), [(Some(31_500), Some(200_000))]);
}

#[test]
pub(super) fn a_text_run_never_asks_for_its_context() {
    let mut core = running("sess_1");
    core.asks_context = false;
    let now = Instant::now();
    let mut fx = Effects::default();
    core.line(
        &json!({"type":"system","subtype":"compact_boundary","session_id":"sess_1"}),
        now,
        &mut fx,
    );
    core.line(
        &json!({"type":"result","subtype":"success","is_error":false,"session_id":"sess_1",
            "usage":{"input_tokens":30}}),
        now,
        &mut fx,
    );
    assert!(fx.writes.is_empty(), "{:?}", fx.writes);
    assert_eq!(core.ask_context(None), None);
}
