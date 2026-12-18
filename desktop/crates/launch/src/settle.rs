#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Wait,
    Capture { drawn: u64 },
    Unsized { waited: u32 },
}

#[derive(Debug, Default)]
pub struct Settling {
    last_drawn: Option<u64>,
    waited: u32,
}

impl Settling {
    pub fn waited(&self) -> u32 {
        self.waited
    }

    pub fn observe(&mut self, sized: bool, drawn: u64, unsized_limit: u32) -> Next {
        let quiet = self.last_drawn == Some(drawn);
        self.last_drawn = Some(drawn);
        self.waited += 1;
        if !sized {
            return if self.waited > unsized_limit {
                Next::Unsized {
                    waited: self.waited,
                }
            } else {
                Next::Wait
            };
        }
        if quiet {
            Next::Capture { drawn }
        } else {
            Next::Wait
        }
    }

    pub fn redrawn_during_composite(&mut self) {
        self.last_drawn = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{Next, Settling};

    const LIMIT: u32 = 30;

    fn run(frames: &[(bool, u64)]) -> Vec<Next> {
        let mut settling = Settling::default();
        frames
            .iter()
            .map(|&(sized, drawn)| settling.observe(sized, drawn, LIMIT))
            .collect()
    }

    #[test]
    fn the_capture_waits_for_a_frame_on_which_nothing_redrew() {
        let next = run(&[(true, 1), (true, 2), (true, 3), (true, 3)]);
        assert_eq!(
            next,
            [
                Next::Wait,
                Next::Wait,
                Next::Wait,
                Next::Capture { drawn: 3 }
            ]
        );
    }

    #[test]
    fn the_first_sized_frame_is_not_taken_while_it_still_redraws() {
        let next = run(&[(true, 1), (true, 2)]);
        assert_eq!(next, [Next::Wait, Next::Wait]);
    }

    #[test]
    fn a_quiet_frame_at_the_wrong_size_keeps_waiting() {
        let next = run(&[(false, 1), (false, 1), (true, 2), (true, 2)]);
        assert_eq!(
            next,
            [
                Next::Wait,
                Next::Wait,
                Next::Wait,
                Next::Capture { drawn: 2 }
            ]
        );
    }

    #[test]
    fn a_window_that_never_reaches_the_screenshot_size_fails_after_the_limit() {
        let mut settling = Settling::default();
        let mut last = Next::Wait;
        for _ in 0..=LIMIT {
            last = settling.observe(false, 1, LIMIT);
        }
        assert_eq!(last, Next::Unsized { waited: LIMIT + 1 });
    }

    #[test]
    fn a_redraw_during_the_composite_delay_needs_a_fresh_quiet_frame() {
        let mut settling = Settling::default();
        settling.observe(true, 4, LIMIT);
        assert_eq!(settling.observe(true, 4, LIMIT), Next::Capture { drawn: 4 });
        settling.redrawn_during_composite();
        assert_eq!(settling.observe(true, 5, LIMIT), Next::Wait);
        assert_eq!(settling.observe(true, 5, LIMIT), Next::Capture { drawn: 5 });
        assert_eq!(settling.waited(), 4);
    }
}
