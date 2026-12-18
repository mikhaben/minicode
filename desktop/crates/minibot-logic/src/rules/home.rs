use minicode_app_client::rules::machine_status::{LinkState, machine_status_kind};
use minicode_protocol::minibot::{MinibotHome, MinibotProfile};

pub const KEEP_IN_MIND_CHARS: usize = 4000;
pub const MINIBOT_NAME_CHARS: usize = 64;

pub fn minibot_name_problem(name: &str) -> Option<String> {
    let chars = minicode_kernel::js_trim(name).chars().count();
    (chars > MINIBOT_NAME_CHARS).then(|| {
        format!("The MiniBot name is too long: minibot_name_chars={MINIBOT_NAME_CHARS}, asked for {chars}")
    })
}

pub fn keep_in_mind_chars(text: &str) -> usize {
    text.trim_end().chars().count()
}

#[derive(Clone, Debug, PartialEq)]
pub enum HomeState<'p> {
    Onboarding {
        profile: &'p MinibotProfile,
        home: Option<&'p MinibotHome>,
    },
    Preparing {
        profile: &'p MinibotProfile,
    },
    Ready {
        profile: &'p MinibotProfile,
        home: &'p MinibotHome,
    },
}

impl HomeState<'_> {
    pub fn kind(&self) -> &'static str {
        match self {
            HomeState::Onboarding { .. } => "onboarding",
            HomeState::Preparing { .. } => "preparing",
            HomeState::Ready { .. } => "ready",
        }
    }
}

pub fn home_state(profile: &MinibotProfile) -> HomeState<'_> {
    match (&profile.home, profile.onboarded) {
        (home, false) => HomeState::Onboarding {
            profile,
            home: home.as_ref(),
        },
        (Some(home), true) => HomeState::Ready { profile, home },
        (None, true) => HomeState::Preparing { profile },
    }
}

pub fn resolve_machine<'l>(chosen: Option<&str>, listed: &'l [String]) -> Option<&'l str> {
    chosen
        .and_then(|chosen| listed.iter().find(|id| id.as_str() == chosen))
        .or_else(|| listed.first())
        .map(String::as_str)
}

pub fn machine_status_label(status: &LinkState) -> String {
    match status {
        LinkState::Failed { message, .. } if !message.is_empty() => message.clone(),
        _ => machine_status_kind(status, None).word().to_owned(),
    }
}
