use crate::focus::ButtonStop;
use std::rc::Rc;

use crate::a11y::Named;
use crate::locator::{Target, locator};
use gpui::{
    App, BoxShadow, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Toggled, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, OPACITY, Theme};

use crate::transition::{self, Transition, ease};

#[derive(Clone, Debug, PartialEq)]
pub struct ToggleLook {
    pub width: Pixels,
    pub height: Pixels,
    pub knob: Pixels,
    pub inset: Pixels,
    pub track_on: Hsla,
    pub track_off: Hsla,
    pub knob_on: Hsla,
    pub knob_off: Hsla,
    pub knob_shadow: Vec<BoxShadow>,
    pub track_motion: Transition,
    pub knob_motion: Transition,
}

impl ToggleLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            width: px(36.),
            height: px(20.),
            knob: px(16.),
            inset: px(2.),
            track_on: theme.accent,
            track_off: theme.stroke_strong,
            knob_on: theme.thumb,
            knob_off: theme.text,
            knob_shadow: Vec::new(),
            track_motion: transition::TAILWIND,
            knob_motion: transition::TAILWIND,
        }
    }

    pub fn minicode_compact(theme: &Theme) -> Self {
        Self {
            width: px(28.),
            height: px(16.),
            knob: px(12.),
            ..Self::minicode(theme)
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            width: px(46.),
            height: px(28.),
            knob: px(22.),
            inset: px(3.),
            track_on: tokens.accent,
            track_off: tokens.sunk2,
            knob_on: tokens.accent_ink,
            knob_off: tokens.ink,
            knob_shadow: tokens.shadow_knob.clone(),
            track_motion: Transition::new(MINIBOT_TRACK, ease::of(tokens.ease)),
            knob_motion: Transition::new(MINIBOT_KNOB, ease::of(tokens.spring)),
        }
    }
}

type ChangeHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    label: SharedString,
    on: bool,
    disabled: bool,
    pending: bool,
    look: ToggleLook,
    on_change: Option<ChangeHandler>,
}

impl Toggle {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on: bool,
        look: ToggleLook,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on,
            disabled: false,
            pending: false,
            look,
            on_change: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn pending(mut self, pending: bool) -> Self {
        self.pending = pending;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

pub const MINIBOT_TRACK: std::time::Duration = std::time::Duration::from_millis(200);
pub const MINIBOT_KNOB: std::time::Duration = std::time::Duration::from_millis(250);

impl RenderOnce for Toggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look;
        let on = self.on;
        let id = self.id;
        let child = |part: &'static str| {
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), part.into())
        };
        let resting = if on {
            look.width - look.knob - look.inset
        } else {
            look.inset
        };
        let left = px(transition::value(
            child("thumb"),
            f32::from(resting),
            look.knob_motion,
            window,
            cx,
        ));
        let track = transition::color(
            child("track"),
            if on { look.track_on } else { look.track_off },
            look.track_motion,
            window,
            cx,
        );
        let knob = if on { look.knob_on } else { look.knob_off };
        let inert = self.disabled || self.pending;
        let loader = self
            .pending
            .then(|| crate::spinner::loader(child("loader"), look.knob - px(4.), track));
        let probe = locator(
            cx,
            if inert {
                Target::Surface
            } else {
                Target::Press
            },
            Some(id.to_string().into()),
            self.label.clone(),
        );
        div()
            .id(id.clone())
            .debug_selector(|| id.to_string())
            .named(Role::Switch, self.label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .children(probe)
            .flex_none()
            .w(look.width)
            .h(look.height)
            .rounded_full()
            .bg(track)
            .child(
                div()
                    .absolute()
                    .top(look.inset)
                    .left(left)
                    .size(look.knob)
                    .rounded_full()
                    .shadow(look.knob_shadow)
                    .bg(knob)
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(loader),
            )
            .when(self.disabled, |toggle| {
                toggle.cursor_not_allowed().opacity(OPACITY.disabled)
            })
            .when_some(self.on_change.filter(|_| !inert), |toggle, change| {
                toggle
                    .cursor_pointer()
                    .button_stop()
                    .on_click(move |_, window, cx| change(!on, window, cx))
            })
    }
}
