#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Waiting {
    pub key: String,
    pub postponed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Shown {
    key: String,
    at: usize,
    postponed: bool,
}

#[derive(Default)]
pub(super) struct QuestionTurn {
    waiting: Vec<Waiting>,
    shown: Option<Shown>,
    unfolded: bool,
    folded: bool,
}

impl QuestionTurn {
    pub(super) fn settle(&mut self, waiting: Vec<Waiting>) -> usize {
        self.waiting = waiting;
        let all_postponed =
            !self.waiting.is_empty() && self.waiting.iter().all(|request| request.postponed);
        if !all_postponed {
            self.unfolded = false;
        }
        let was_folded = std::mem::replace(&mut self.folded, all_postponed && !self.unfolded);
        let at = match self.shown.take() {
            Some(shown) if !was_folded && !self.folded => self.follow(&shown),
            _ => self.next_new(0).unwrap_or(0),
        };
        self.show(at);
        at
    }

    pub(super) fn is_folded(&self) -> bool {
        self.folded
    }

    pub(super) fn step(&mut self, delta: isize) {
        let Some(shown) = &self.shown else {
            return;
        };
        let last = self.waiting.len().saturating_sub(1);
        self.show(shown.at.saturating_add_signed(delta).min(last));
    }

    pub(super) fn unfold(&mut self) {
        self.unfolded = true;
        self.folded = false;
    }

    pub(super) fn pass(&mut self) {
        self.unfolded = false;
        self.shown = None;
    }

    fn follow(&self, shown: &Shown) -> usize {
        let now = self
            .waiting
            .iter()
            .position(|request| request.key == shown.key);
        match now {
            Some(at) if shown.postponed || !self.waiting[at].postponed => at,
            Some(at) => self.next_new(at).unwrap_or(at),
            None => self
                .next_new(shown.at)
                .unwrap_or_else(|| shown.at.min(self.waiting.len().saturating_sub(1))),
        }
    }

    fn next_new(&self, from: usize) -> Option<usize> {
        let new = |at: &usize| !self.waiting[*at].postponed;
        let count = self.waiting.len();
        (from..count).find(new).or_else(|| (0..count).find(new))
    }

    fn show(&mut self, at: usize) {
        self.shown = self.waiting.get(at).map(|request| Shown {
            key: request.key.clone(),
            at,
            postponed: request.postponed,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(requests: &[(&str, bool)]) -> Vec<Waiting> {
        requests
            .iter()
            .map(|(key, postponed)| Waiting {
                key: (*key).to_owned(),
                postponed: *postponed,
            })
            .collect()
    }

    #[test]
    fn postponing_moves_to_the_next_new_question_and_folds_after_the_last() {
        let mut turn = QuestionTurn::default();
        assert_eq!(
            turn.settle(waiting(&[("a", false), ("b", false), ("c", false)])),
            0
        );
        turn.step(1);
        assert_eq!(
            turn.settle(waiting(&[("a", false), ("b", true), ("c", false)])),
            2
        );
        assert_eq!(
            turn.settle(waiting(&[("a", false), ("b", true), ("c", true)])),
            0
        );
        assert!(!turn.is_folded());
        assert_eq!(
            turn.settle(waiting(&[("a", true), ("b", true), ("c", true)])),
            0
        );
        assert!(turn.is_folded());
    }

    #[test]
    fn an_answer_moves_on_past_postponed_questions() {
        let mut turn = QuestionTurn::default();
        turn.settle(waiting(&[("a", false), ("b", true), ("c", false)]));
        assert_eq!(turn.settle(waiting(&[("b", true), ("c", false)])), 1);
    }

    #[test]
    fn stepping_back_to_a_postponed_question_keeps_it_open_while_others_wait() {
        let all = || waiting(&[("a", true), ("b", false)]);
        let mut turn = QuestionTurn::default();
        assert_eq!(turn.settle(all()), 1);
        turn.step(-1);
        assert_eq!(turn.settle(all()), 0);
        turn.pass();
        assert_eq!(turn.settle(all()), 1, "Later again returns to the new one");
    }

    #[test]
    fn an_unfolded_line_stays_open_through_answers_until_later_or_a_new_question() {
        let mut turn = QuestionTurn::default();
        turn.settle(waiting(&[("a", true), ("b", true)]));
        assert!(turn.is_folded());
        turn.unfold();
        assert_eq!(turn.settle(waiting(&[("a", true), ("b", true)])), 0);
        assert_eq!(turn.settle(waiting(&[("b", true)])), 0);
        assert!(!turn.is_folded());
        turn.pass();
        turn.settle(waiting(&[("b", true)]));
        assert!(turn.is_folded());
        assert_eq!(turn.settle(waiting(&[("b", true), ("c", false)])), 1);
        assert!(!turn.is_folded());
    }
}
