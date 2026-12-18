use super::*;

const ASKED: &str = "Unify the phone's model controls into one button.\n\nKeep effort per model.";

fn prompts(fx: &Effects) -> Vec<(&str, &str)> {
    fx.signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::AgentPrompt { call_id, prompt }) => {
                Some((call_id.as_str(), prompt.as_str()))
            }
            _ => None,
        })
        .collect()
}

fn first_at(fx: &Effects, wanted: impl Fn(&HarnessEvent) -> bool) -> usize {
    fx.signals
        .iter()
        .position(|signal| matches!(signal, HarnessSignal::Event(event) if wanted(event)))
        .expect("the event was sent")
}

fn called(id: &str, name: &str, input: Value) -> Value {
    json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
        "message":{"model":"claude-haiku-5-5","id":format!("msg_{id}"),"role":"assistant",
        "content":[{"type":"tool_use","id":id,"name":name,"input":input}]}})
}

#[test]
fn an_agent_call_reports_the_prompt_its_parent_sent() {
    let mut core = running(SID);
    let call = "toolu_agent";
    let input = json!({"description":"Mobile unified model picker","prompt":ASKED,
        "subagent_type":"general-purpose"});
    let streamed = serde_json::to_string(&input).expect("input serializes");
    let (head, tail) = streamed.split_at(streamed.len() / 2);
    let fx = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{
                "type":"content_block_start","index":0,"content_block":{"type":"tool_use",
                "id":call,"name":"Agent","input":{}}}}),
            block_delta(head),
            block_delta(tail),
            called(call, "Agent", input),
        ],
    );
    assert!(!prompts(&fx).is_empty());
    assert!(prompts(&fx).iter().all(|sent| *sent == (call, ASKED)));
    let started = first_at(
        &fx,
        |event| matches!(event, HarnessEvent::ToolStarted { call_id, .. } if call_id == call),
    );
    let prompted = first_at(&fx, |event| {
        matches!(event, HarnessEvent::AgentPrompt { .. })
    });
    assert!(started < prompted);
}

#[test]
fn an_agent_call_seen_only_whole_reports_its_prompt() {
    let mut core = running(SID);
    let fx = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            called(
                "toolu_whole",
                "Agent",
                json!({"description":"Survey","prompt":"Survey the rail."}),
            ),
        ],
    );
    assert_eq!(prompts(&fx), [("toolu_whole", "Survey the rail.")]);
}

#[test]
fn only_an_agent_call_with_a_prompt_reports_one() {
    let mut core = running(SID);
    let fx = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            called("toolu_bare", "Agent", json!({"description":"Survey"})),
            called(
                "toolu_shell",
                "Bash",
                json!({"command":"ls","prompt":"not a subagent"}),
            ),
        ],
    );
    assert!(prompts(&fx).is_empty());
}
