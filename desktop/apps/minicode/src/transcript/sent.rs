use super::*;
use minicode_theme::MOTION;
use minicode_ui::motion::CubicBezier;
use std::time::Duration;

pub const SETTLE: Duration = MOTION.base;
pub const LEAVE: Duration = MOTION.quick;
pub const LEAVE_DROP: f32 = 8.;

#[derive(Default)]
pub struct Sent<'a> {
    pub prompts: Vec<Arc<UserTurnView>>,
    pub held: HashSet<String>,
    pub promoted: HashSet<String>,
    pub now: Option<Instant>,
    pub animate_arrivals: bool,
    pub grown: Option<&'a [Arc<Block>]>,
}

#[derive(Default)]
pub(super) struct PendingLooks {
    held: HashSet<String>,
    settling: HashMap<String, Instant>,
    leaving: Vec<(Arc<UserTurnView>, Instant)>,
    handover: Option<(String, HarnessId)>,
}

impl PendingLooks {
    pub(super) fn is_pending(&self, turn_id: &str) -> bool {
        self.held.contains(turn_id) || self.leaving.iter().any(|(ghost, _)| ghost.id == turn_id)
    }

    pub(super) fn has_handoff(&self, turn: &UserTurnView) -> bool {
        turn.block.handoff.is_some()
            || self
                .handover
                .as_ref()
                .is_some_and(|(prompt, _)| prompt == &turn.id)
    }
}

fn ease(progress: f32) -> f32 {
    let [x1, y1, x2, y2] = MOTION.ease;
    CubicBezier::new(x1, y1, x2, y2).at(progress.clamp(0., 1.))
}

fn progress(since: Instant, now: Instant, span: Duration) -> f32 {
    now.saturating_duration_since(since).as_secs_f32() / span.as_secs_f32()
}

fn unsent(prompt: &UserTurnView) -> Option<Arc<UserTurnView>> {
    let Block::User(user) = prompt.block.block().as_ref() else {
        return None;
    };
    let block = UserMessage::new(Arc::new(Block::User(UserBlock {
        turn: None,
        ..user.clone()
    })))?;
    Some(Arc::new(UserTurnView {
        block,
        ..prompt.clone()
    }))
}

impl Transcript {
    pub(crate) fn sync_sent(&mut self, host: &HostSession, sent: Sent) {
        let Sent {
            mut prompts,
            held,
            promoted,
            now,
            animate_arrivals,
            grown,
        } = sent;
        let looks = &mut self.pending;
        if let Some(now) = now {
            let stays = |prompt: &UserTurnView| {
                prompts.iter().any(|kept| kept.id == prompt.id)
                    || host
                        .session
                        .blocks
                        .iter()
                        .any(|block| block.id() == prompt.block.id)
            };
            for prompt in &self.sent_prompts {
                if !looks.held.contains(&prompt.id) || held.contains(&prompt.id) {
                    continue;
                }
                if stays(prompt) {
                    looks.settling.insert(prompt.id.clone(), now);
                } else if let Some(ghost) = unsent(prompt) {
                    looks.leaving.push((ghost, now));
                }
            }
            let settling = &mut looks.settling;
            looks.leaving.retain(|(ghost, since)| {
                if stays(ghost) {
                    settling.insert(ghost.id.clone(), now);
                    return false;
                }
                progress(*since, now, LEAVE) < 1.
            });
            settling.retain(|_, since| progress(*since, now, SETTLE) < 1.);
        } else {
            looks.settling.clear();
            looks.leaving.clear();
        }
        looks.handover = host.session.handoff.as_ref().and_then(|pending| {
            prompts
                .iter()
                .find(|prompt| !prompt.block.text.trim_start().starts_with('/'))
                .map(|prompt| (prompt.id.clone(), pending.from))
        });
        let ghosts = looks
            .leaving
            .iter()
            .filter(|(ghost, _)| !prompts.iter().any(|prompt| prompt.id == ghost.id))
            .map(|(ghost, _)| ghost.clone())
            .collect::<Vec<_>>();
        prompts.splice(0..0, ghosts);
        looks.held = held;
        self.sent_prompts = prompts;
        self.promoted_drafts = promoted;
        self.sync_appearance(host, now, animate_arrivals, grown);
    }

    pub fn leaves_by(&self) -> Option<Instant> {
        self.pending
            .leaving
            .iter()
            .map(|(_, since)| *since + LEAVE)
            .max()
    }

    pub fn pending_moves(&self, now: Instant) -> bool {
        self.pending
            .settling
            .values()
            .any(|since| progress(*since, now, SETTLE) < 1.)
            || self.leaves_by().is_some_and(|by| now < by)
    }

    pub(super) fn handoff_line(
        &self,
        turn_id: &str,
        block: &UserBlock,
        theme: &Theme,
    ) -> Option<AnyElement> {
        let pending = self
            .pending
            .handover
            .as_ref()
            .filter(|(prompt, _)| prompt == turn_id)
            .map(|(_, from)| {
                let title = harness_title(from).unwrap_or(from.as_str());
                (*from, format!("Continued from {title}"))
            });
        let (from, label) = block
            .handoff
            .as_ref()
            .map(|handoff| {
                (
                    handoff.from,
                    handoff_label(&handoff.from, handoff.messages, handoff.omitted),
                )
            })
            .or(pending)?;
        Some(
            conversation_line(
                format!("handoff-{turn_id}"),
                Some(harness_mono_mark(
                    &from,
                    px(CONVERSATION_ICON),
                    theme.text_tertiary,
                )),
                label,
                theme,
            )
            .into_any_element(),
        )
    }

    pub(super) fn pending_look(&self, turn_id: &str, now: Instant) -> f32 {
        if self.pending.held.contains(turn_id) || self.leaving(turn_id).is_some() {
            return 1.;
        }
        self.pending
            .settling
            .get(turn_id)
            .map_or(0., |since| 1. - ease(progress(*since, now, SETTLE)))
    }

    fn leaving(&self, turn_id: &str) -> Option<Instant> {
        self.pending
            .leaving
            .iter()
            .find(|(ghost, _)| ghost.id == turn_id)
            .map(|(_, since)| *since)
    }

    pub(super) fn leaving_frame(&self, turn_id: &str, now: Instant) -> Option<(Pixels, f32)> {
        let gone = ease(progress(self.leaving(turn_id)?, now, LEAVE));
        Some((px(LEAVE_DROP * gone), 1. - gone))
    }
}
