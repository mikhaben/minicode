use super::*;

pub(crate) fn indicator(
    id: String,
    card: &Card,
    selected: bool,
    family: OrbFamily,
    theme: &Theme,
) -> impl IntoElement + use<> {
    HeldIndicator {
        id,
        card: card.clone(),
        selected,
        family,
        theme: *theme,
    }
}

pub(super) fn status_ink(
    kind: RowIndicatorKind,
    theme: &Theme,
    palette: minicode_ui::OrbPalette,
) -> gpui::Hsla {
    use RowIndicatorKind as Kind;
    let inks = minicode_ui::orb::Inks::for_palette(theme, palette);
    let state = match kind {
        Kind::Needs => OrbState::Attention,
        Kind::Working | Kind::Sending | Kind::Background => OrbState::Working,
        Kind::Failed => OrbState::Error,
        Kind::Unseen => OrbState::Done,
        Kind::Draft | Kind::Time => return theme.text_tertiary,
    };
    inks.state_palette(minicode_ui::orb::OrbMotion::State(state), OrbFamily::Dots)
        .main
        .into()
}

pub(super) fn without_trailing_dots(word: &str) -> String {
    word.trim_end_matches(['.', '\u{2026}']).to_owned()
}

fn row_state(kind: RowIndicatorKind, question: bool) -> Option<OrbState> {
    use RowIndicatorKind as Kind;
    match kind {
        Kind::Needs if question => Some(OrbState::Question),
        Kind::Needs => Some(OrbState::Attention),
        Kind::Failed => Some(OrbState::Error),
        Kind::Unseen => Some(OrbState::Done),
        Kind::Background => Some(OrbState::Background),
        Kind::Working => Some(OrbState::Working),
        Kind::Sending => Some(OrbState::Sending),
        Kind::Draft | Kind::Time => None,
    }
}

#[derive(IntoElement)]
struct HeldIndicator {
    id: String,
    card: Card,
    selected: bool,
    family: OrbFamily,
    theme: Theme,
}

impl gpui::RenderOnce for HeldIndicator {
    fn render(mut self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let id = self.id;
        let selected = self.selected;
        let family = self.family;
        let theme = &self.theme;
        let card = &mut self.card;
        let asks = card.label.contains("Needs input: question");
        let limited = card.limited();
        let state = if limited {
            OrbState::Limit
        } else {
            row_state(card.indicator.kind, asks).unwrap_or(OrbState::Idle)
        };
        let question;
        (card.indicator, card.agents, card.agent_counts, question) = minicode_ui::orb::hold::status(
            format!("{id}-held-indicator"),
            state,
            (card.indicator.clone(), card.agents, card.agent_counts, asks),
            window,
            cx,
        );
        use RowIndicatorKind as Kind;
        let indicator = &card.indicator;
        let vivid = vivid_status(cx);
        let palette = minicode_ui::orb_palette(cx);
        let asks_on = card.works_on.filter(|_| indicator.kind == Kind::Needs);
        let work = asks_on.unwrap_or(indicator.kind);
        let beside = row_state(work, question)
            .filter(|state| matches!(state, OrbState::Working | OrbState::Background))
            .filter(|_| limited || asks_on.is_some());
        let waits = limited && beside.is_none();
        let counts = !vivid
            && matches!(work, Kind::Working | Kind::Sending | Kind::Background)
            && card.agents > 0;
        let ink = if waits {
            minicode_ui::orb::Inks::for_palette(theme, palette)
                .state_palette(
                    minicode_ui::orb::OrbMotion::State(OrbState::Limit),
                    OrbFamily::Dots,
                )
                .main
                .into()
        } else {
            let shown = if counts { work } else { indicator.kind };
            status_ink(shown, theme, palette)
        };
        let state = if limited {
            Some(OrbState::Limit)
        } else {
            row_state(indicator.kind, question)
        };
        let limit = card
            .scheduled_resume
            .as_deref()
            .map_or_else(|| "Limit reached".to_owned(), |at| format!("Resumes {at}"));
        let asked = if question { "Question" } else { "Approval" };
        let word = || without_trailing_dots(indicator.label.as_deref().unwrap_or_default());
        let label = SharedString::from(if waits {
            if vivid {
                limit.clone()
            } else {
                card.scheduled_resume.clone().unwrap_or_default()
            }
        } else {
            match indicator.kind {
                Kind::Working | Kind::Sending | Kind::Background | Kind::Failed | Kind::Unseen
                    if vivid =>
                {
                    word()
                }
                _ if counts => card.agents.to_string(),
                Kind::Needs if !vivid => String::new(),
                Kind::Needs => asked.to_owned(),
                Kind::Working | Kind::Sending | Kind::Background | Kind::Failed | Kind::Unseen => {
                    String::new()
                }
                Kind::Draft | Kind::Time => {
                    indicator.label.clone().unwrap_or_else(|| card.time.clone())
                }
            }
        });
        let spoken = if asks_on.is_some() {
            let work = match (asks_on, card.agents) {
                (Some(Kind::Background), 0) => "background".to_owned(),
                (Some(Kind::Background), agents) => format!("{agents} background"),
                (_, 0) => "working".to_owned(),
                (_, agents) => format!("{agents} working"),
            };
            format!("{asked}, {work}").into()
        } else if beside.is_some() {
            format!("{limit}, {}", word()).into()
        } else if waits {
            limit.into()
        } else {
            label.clone()
        };
        let breakdown = card
            .agent_counts
            .breakdown()
            .filter(|_| !waits && matches!(work, Kind::Working | Kind::Sending | Kind::Background));
        let draft = !limited && indicator.kind == Kind::Draft;
        let beside = beside.map(|state| RowOrb {
            id: format!("{id}-work"),
            state: Some(state),
            selected,
            draft: false,
            family,
        });
        div()
            .id(SharedString::from(format!("{id}-status")))
            .debug_selector({
                let selector = format!("{id}-status");
                move || selector.clone()
            })
            .named(Role::Status, spoken)
            .when_some(breakdown, |row, breakdown| {
                row.aria_description(breakdown.clone())
                    .tooltip(minicode_ui::tooltip::tooltip(breakdown))
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(STATUS_GAP))
            .text_step(META_TEXT)
            .font_features(tabular_nums())
            .text_color(ink)
            .when(counts, |row| row.font_weight(FontWeight::BOLD))
            .children(draft.then(|| Icon::new(HugeIcon::CircleDashed, px(META_ICON), ink)))
            .child(RowOrb {
                id,
                state,
                selected,
                draft,
                family,
            })
            .children(beside)
            .when(!label.is_empty(), |row| row.child(label))
    }
}
