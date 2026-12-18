use gpui::{
    App, Bounds, Global, IntoElement, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, SharedString, Styled, Window, canvas,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Press,
    Field,
    Surface,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Find {
    Id(String),
    Label(String),
}

impl std::fmt::Display for Find {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Find::Id(id) => write!(f, "id {id:?}"),
            Find::Label(label) => write!(f, "label starting {label:?}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Located {
    pub target: Target,
    pub id: Option<SharedString>,
    pub label: SharedString,
    pub bounds: Bounds<Pixels>,
}

#[derive(Default)]
struct Locating {
    frames: u64,
    frame: Vec<Located>,
}

impl Global for Locating {}

pub fn start_locating(cx: &mut App) {
    cx.set_global(Locating::default());
}

pub fn stop_locating(cx: &mut App) {
    if cx.has_global::<Locating>() {
        cx.remove_global::<Locating>();
    }
}

pub fn locating(cx: &App) -> bool {
    cx.has_global::<Locating>()
}

pub fn begin_frame(cx: &mut App) {
    if cx.has_global::<Locating>() {
        let locating = cx.global_mut::<Locating>();
        locating.frames += 1;
        locating.frame.clear();
    }
}

pub fn frames(cx: &App) -> u64 {
    cx.try_global::<Locating>()
        .map_or(0, |locating| locating.frames)
}

pub fn located(cx: &App) -> &[Located] {
    cx.try_global::<Locating>()
        .map_or(&[], |locating| locating.frame.as_slice())
}

pub fn fresh_frame(window: &mut Window, cx: &mut App) -> Vec<Located> {
    begin_frame(cx);
    window.refresh();
    window.draw(cx).clear(cx);
    located(cx).to_vec()
}

pub fn locator(
    cx: &App,
    target: Target,
    id: Option<SharedString>,
    label: SharedString,
) -> Option<impl IntoElement + use<>> {
    locating(cx).then(|| probe(target, id, label))
}

pub fn probe(
    target: Target,
    id: Option<SharedString>,
    label: SharedString,
) -> impl IntoElement + use<> {
    canvas(
        move |bounds, window, cx| {
            let visible = bounds.intersect(&window.content_mask().bounds);
            if !visible.is_empty() && cx.has_global::<Locating>() {
                cx.global_mut::<Locating>().frame.push(Located {
                    target,
                    id,
                    label,
                    bounds: visible,
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn surface<I: Into<SharedString>, L: Into<SharedString>>(
    cx: &App,
    id: I,
    label: L,
) -> Option<impl IntoElement + use<I, L>> {
    locator(cx, Target::Surface, Some(id.into()), label.into())
}

pub fn find<'a>(
    located: &'a [Located],
    find: &Find,
    target: Option<Target>,
) -> Option<&'a Located> {
    find_in(
        located
            .iter()
            .filter(|item| target.is_none_or(|target| item.target == target)),
        find,
    )
}

pub fn find_in<'a>(
    located: impl IntoIterator<Item = &'a Located>,
    find: &Find,
) -> Option<&'a Located> {
    let matches: Vec<_> = located
        .into_iter()
        .filter(|item| match find {
            Find::Id(id) => item.id.as_deref() == Some(id.as_str()),
            Find::Label(prefix) => item.label.starts_with(prefix.as_str()),
        })
        .collect();
    assert!(
        matches.len() <= 1,
        "ambiguous locator {find} matched {} elements: {matches:#?}",
        matches.len()
    );
    matches.first().copied()
}

pub fn press(located: &Located, window: &mut Window, cx: &mut App) {
    let position = located.bounds.center();
    let modifiers = Modifiers::default();
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers,
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
        }),
        cx,
    );
}

fn typed_key(character: char) -> Keystroke {
    let key = match character {
        ' ' => "space".to_owned(),
        '\n' => "enter".to_owned(),
        '\t' => "tab".to_owned(),
        other => other.to_lowercase().collect(),
    };
    Keystroke {
        modifiers: Modifiers {
            shift: character.is_uppercase(),
            ..Modifiers::default()
        },
        key,
        key_char: Some(character.to_string()),
    }
}

pub fn type_text(text: &str, window: &mut Window, cx: &mut App) -> Result<(), String> {
    for character in text.chars() {
        if !window.dispatch_keystroke(typed_key(character), cx) {
            return Err(format!(
                "typing {character:?} reached no text input, so the field did not take focus"
            ));
        }
    }
    Ok(())
}
