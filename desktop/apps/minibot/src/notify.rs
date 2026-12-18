use minicode_notifications::machines::Presentation;
use minicode_notifications::{Cue, Subject};

pub const BANNER_TITLE: &str = "Mini";

pub struct MiniPresentation;

impl Presentation for MiniPresentation {
    fn title(&self) -> &str {
        BANNER_TITLE
    }

    fn sound(&self) -> bool {
        true
    }

    fn allows(&self, _: &Subject) -> bool {
        true
    }

    fn play_cue(&self, _: Cue, _: &Subject) -> bool {
        false
    }
}
