#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HeldBanner {
    pub run_id: String,
    pub background: Option<BackgroundHold>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BackgroundHold {
    deadline_timer: u64,
    expired: bool,
    wake: WakeGrace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WakeGrace {
    NotStarted,
    Running(u64),
    Over,
}

impl BackgroundHold {
    pub(super) fn new(deadline_timer: u64) -> BackgroundHold {
        BackgroundHold {
            deadline_timer,
            expired: false,
            wake: WakeGrace::NotStarted,
        }
    }

    pub(super) fn timer_fired(&mut self, timer: u64) {
        if self.deadline_timer == timer {
            self.expired = true;
        }
        if self.wake == WakeGrace::Running(timer) {
            self.wake = WakeGrace::Over;
        }
    }

    pub(super) fn background_again(&mut self) {
        self.wake = WakeGrace::NotStarted;
    }

    pub(super) fn needs_wake_grace(&self) -> bool {
        self.wake == WakeGrace::NotStarted
    }

    pub(super) fn wake_grace_started(&mut self, timer: u64) {
        self.wake = WakeGrace::Running(timer);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HeldFacts {
    pub started: bool,
    pub archived: bool,
    pub sending: bool,
    pub background: bool,
    pub stopping: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldStep {
    Wait,
    Drop,
    Announce { background_running: bool },
}

pub(super) fn step(held: &HeldBanner, facts: HeldFacts) -> HeldStep {
    if facts.started || facts.archived {
        return HeldStep::Drop;
    }
    if facts.sending {
        return HeldStep::Wait;
    }
    let Some(hold) = &held.background else {
        return HeldStep::Announce {
            background_running: false,
        };
    };
    if facts.stopping || (facts.background && hold.expired) {
        return HeldStep::Announce {
            background_running: facts.background,
        };
    }
    if !facts.background && hold.wake == WakeGrace::Over {
        return HeldStep::Announce {
            background_running: false,
        };
    }
    HeldStep::Wait
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEADLINE: u64 = 1;
    const WAKE: u64 = 2;

    fn held() -> HeldBanner {
        HeldBanner {
            run_id: "run".to_owned(),
            background: Some(BackgroundHold::new(DEADLINE)),
        }
    }

    fn facts() -> HeldFacts {
        HeldFacts {
            started: false,
            archived: false,
            sending: false,
            background: true,
            stopping: false,
        }
    }

    fn fired(mut banner: HeldBanner, timer: u64) -> HeldBanner {
        banner.background.as_mut().unwrap().timer_fired(timer);
        banner
    }

    fn grace_running() -> HeldBanner {
        let mut banner = held();
        banner.background.as_mut().unwrap().wake_grace_started(WAKE);
        banner
    }

    const ANNOUNCE_RUNNING: HeldStep = HeldStep::Announce {
        background_running: true,
    };
    const ANNOUNCE_DONE: HeldStep = HeldStep::Announce {
        background_running: false,
    };

    #[test]
    fn held_banner_waits_while_the_work_runs_and_a_new_turn_drops_it() {
        assert_eq!(step(&held(), facts()), HeldStep::Wait);
        let started = HeldFacts {
            started: true,
            ..facts()
        };
        assert_eq!(step(&held(), started), HeldStep::Drop);
    }

    #[test]
    fn held_banner_announces_at_the_deadline_with_the_work_still_running() {
        assert_eq!(step(&fired(held(), DEADLINE), facts()), ANNOUNCE_RUNNING);
    }

    #[test]
    fn held_banner_gives_the_agent_its_wake_grace_once_the_work_ended() {
        let ended = HeldFacts {
            background: false,
            ..facts()
        };
        assert_eq!(step(&grace_running(), ended), HeldStep::Wait);
        assert_eq!(step(&fired(grace_running(), WAKE), ended), ANNOUNCE_DONE);
        assert_eq!(step(&fired(held(), WAKE), ended), HeldStep::Wait);
    }

    #[test]
    fn held_banner_announces_when_the_daemon_stops() {
        let stopping = HeldFacts {
            stopping: true,
            ..facts()
        };
        assert_eq!(step(&held(), stopping), ANNOUNCE_RUNNING);
    }

    #[test]
    fn held_banner_keeps_the_undo_rule() {
        let undo = HeldBanner {
            run_id: "run".to_owned(),
            background: None,
        };
        let sending = HeldFacts {
            sending: true,
            background: false,
            ..facts()
        };
        assert_eq!(step(&undo, sending), HeldStep::Wait);
        let gone = HeldFacts {
            sending: false,
            ..sending
        };
        assert_eq!(step(&undo, gone), ANNOUNCE_DONE);
        let archived = HeldFacts {
            archived: true,
            ..gone
        };
        assert_eq!(step(&undo, archived), HeldStep::Drop);
    }
}
