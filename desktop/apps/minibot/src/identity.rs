use gpui::{AnyElement, IntoElement, px};
use minicode_minibot_logic::rules::agent_reports::session_tone;
use minicode_minibot_logic::rules::subagents::agent_mascot;
use minicode_theme::MiniTokens;

use crate::{live::Live, mascot, queue::AskedFace};

pub fn name(live: &Live) -> String {
    if live.follows().is_some() {
        live.home
            .as_ref()
            .map(|home| home.session.title.trim())
            .filter(|name| !name.is_empty())
            .unwrap_or("Untitled")
            .to_owned()
    } else {
        live.profile
            .as_ref()
            .map_or("Mini".into(), |profile| profile.name.clone())
    }
}

pub fn kind(live: &Live) -> AskedFace {
    match live.follows() {
        Some(id)
            if live
                .home
                .as_ref()
                .is_some_and(|home| home.session.parent_session_id.is_some()) =>
        {
            AskedFace::Agent(agent_mascot(id, None))
        }
        Some(id) => AskedFace::Session(session_tone(id)),
        None => AskedFace::Bot,
    }
}

pub fn face(live: &Live, id: String, size: f32, tokens: &MiniTokens, moving: bool) -> AnyElement {
    let profile = live.profile.as_ref();
    match kind(live) {
        AskedFace::Bot => mascot::live_face(
            id,
            mascot::shape(profile.map(|p| p.shape.as_str())),
            mascot::profile_color(profile.map(|p| p.color.as_str()), tokens),
            px(size),
            tokens,
            moving,
        )
        .into_any_element(),
        kind => crate::queue::face(tokens, kind, profile, size),
    }
}
