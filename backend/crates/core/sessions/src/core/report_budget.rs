use crate::agents::reports::{batch_part_text, fit_reports, routine};
use crate::command::PROMPT_CHARS;
use minicode_protocol::sessions::{AgentMessage, ContextUsage};
use minicode_transcript::agent_app::BatchPart;

const MIN_REPORT_CHARS: u64 = 16_000;
const CHARS_PER_TOKEN: u64 = 4;

fn report_budget(context: Option<&ContextUsage>) -> usize {
    context
        .and_then(|usage| usage.window.map(|window| window.saturating_sub(usage.used)))
        .map_or(PROMPT_CHARS, |left| {
            left.saturating_mul(CHARS_PER_TOKEN / 2)
                .clamp(MIN_REPORT_CHARS, PROMPT_CHARS)
        }) as usize
}

pub(super) fn render(
    messages: &[AgentMessage],
    text: &str,
    part: Option<BatchPart>,
    used: usize,
    context: Option<&ContextUsage>,
) -> String {
    if messages.iter().any(routine) {
        let target = report_budget(context).saturating_sub(used);
        if let Some(compact) = fit_reports(messages, part, target)
            && used + compact.chars().count() <= PROMPT_CHARS as usize
        {
            return compact;
        }
    }
    batch_part_text(messages, text, part, used)
}

#[cfg(test)]
mod reports {
    use super::*;
    use minicode_protocol::sessions::{AgentMessageKind, AgentMessageStatus};

    #[test]
    fn reports_reserve_half_the_remaining_context_with_a_floor_and_ceiling() {
        let usage = |used| ContextUsage {
            used,
            window: Some(200_000),
        };
        assert_eq!(report_budget(Some(&usage(150_000))), 100_000);
        assert_eq!(report_budget(None), 256_000);
        assert_eq!(
            report_budget(Some(&ContextUsage {
                used: 10,
                window: None
            })),
            256_000
        );
        assert_eq!(report_budget(Some(&usage(199_000))), 16_000);
        assert_eq!(report_budget(Some(&usage(0))), 256_000);
    }

    #[test]
    fn escaping_and_a_prompt_count_before_shortening_the_longest_result() {
        let outcome = |id: &str, body: String| AgentMessage {
            kind: AgentMessageKind::Outcome,
            status: Some(AgentMessageStatus::Settled),
            delivery_id: Some(id.into()),
            to: "parent".into(),
            body,
            ..Default::default()
        };
        let reports = [
            outcome("a", "short".repeat(800)),
            outcome("b", format!("begin{}end", "&".repeat(14_000))),
        ];
        let context = ContextUsage {
            used: 199_000,
            window: Some(200_000),
        };
        let text = render(&reports, "", Some(BatchPart::More), 6000, Some(&context));
        assert!(text.chars().count() + 6000 <= 16_000);
        assert!(text.contains(&reports[0].body));
        assert!(text.contains("begin") && text.contains("end") && text.contains("sessions read"));
        assert!(text.contains("more=\"true\""));
    }
}
