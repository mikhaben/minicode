use std::rc::Rc;

use crate::type_scale::{PX_12, PX_14, TextStep, TypeScaled};
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement,
    Keystroke, ParentElement, Pixels, Render, Role, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, Theme};

use crate::a11y::Named;
use crate::keycap::{Keycap, KeycapLook};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reject {
    Reserved,
    Conflict(SharedString),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShortcutEvent {
    Record(Keystroke),
    Disable,
    Reject(Reject),
    Reassign(Keystroke),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShortcutLook {
    pub height: Pixels,
    pub padding_x: Pixels,
    pub radius: Pixels,
    pub border: Hsla,
    pub recording_border: Hsla,
    pub fill: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub text_size: TextStep,
    pub keycap: KeycapLook,
}

impl ShortcutLook {
    pub fn minicode(theme: &Theme, mono_family: impl Into<SharedString>) -> Self {
        Self {
            height: px(28.),
            padding_x: px(8.),
            radius: RADIUS_DESKTOP.sm,
            border: theme.stroke_control,
            recording_border: theme.accent,
            fill: theme.fill_subtle,
            ink: theme.text,
            muted: theme.text_tertiary,
            text_size: PX_12,
            keycap: KeycapLook::minicode(theme, mono_family),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            height: px(36.),
            padding_x: px(8.),
            radius: tokens.r_xl,
            border: gpui::transparent_black(),
            recording_border: tokens.accent,
            fill: tokens.sunk,
            ink: tokens.ink,
            muted: tokens.ink3,
            text_size: PX_14,
            keycap: KeycapLook::minibot(tokens),
        }
    }
}

const MODIFIER_KEYS: [&str; 6] = [
    "shift", "control", "alt", "platform", "function", "capslock",
];

pub fn recordable(keystroke: &Keystroke) -> bool {
    let key = keystroke.key.as_str();
    if key.is_empty() || MODIFIER_KEYS.contains(&key) {
        return false;
    }
    let modifiers = &keystroke.modifiers;
    let function_key = key.len() > 1 && key.starts_with('f') && key[1..].parse::<u8>().is_ok();
    function_key || modifiers.platform || modifiers.control || modifiers.alt
}

pub fn bare(keystroke: &Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    !(modifiers.platform || modifiers.control || modifiers.alt || modifiers.shift)
}

pub const RECORDING_HINT: &str = "Del disables · Esc cancels";
pub const REASSIGN: &str = "Reassign";

type Validate = Rc<dyn Fn(&Keystroke) -> Result<(), Reject>>;

pub struct ShortcutField {
    id: SharedString,
    current: Option<Keystroke>,
    label: SharedString,
    display: Option<SharedString>,
    preview: SharedString,
    recording: bool,
    focus: FocusHandle,
    look: ShortcutLook,
    validate: Validate,
    notice: Option<SharedString>,
    taken: Option<Keystroke>,
    _intercept: Option<Subscription>,
    _focus: Vec<Subscription>,
}

impl EventEmitter<ShortcutEvent> for ShortcutField {}

impl Focusable for ShortcutField {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ShortcutField {
    pub fn new(
        id: impl Into<SharedString>,
        current: Option<Keystroke>,
        look: ShortcutLook,
        validate: impl Fn(&Keystroke) -> Result<(), Reject> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = id.into();
        Self {
            label: format!("Change {id} shortcut").into(),
            id,
            current,
            display: None,
            preview: SharedString::default(),
            recording: false,
            focus: cx.focus_handle().tab_stop(true),
            look,
            validate: Rc::new(validate),
            notice: None,
            taken: None,
            _intercept: None,
            _focus: Vec::new(),
        }
    }

    pub fn current(&self) -> Option<&Keystroke> {
        self.current.as_ref()
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    pub fn taken(&self) -> Option<&Keystroke> {
        self.taken.as_ref()
    }

    pub fn reassign(&mut self, cx: &mut Context<Self>) {
        let Some(keystroke) = self.taken.take() else {
            return;
        };
        self.current = Some(keystroke.clone());
        self.display = None;
        self.stop(cx);
        cx.emit(ShortcutEvent::Reassign(keystroke));
    }

    pub fn display_value(&self) -> SharedString {
        if self.recording {
            return self.notice.clone().unwrap_or_else(|| {
                if self.preview.is_empty() {
                    "Record…".into()
                } else {
                    self.preview.clone()
                }
            });
        }
        self.display.clone().unwrap_or_else(|| {
            self.current
                .as_ref()
                .map(|key| crate::keycap::keystroke_label(key, cfg!(target_os = "macos")).into())
                .unwrap_or_else(|| "Disabled".into())
        })
    }

    pub fn set_display(&mut self, display: Option<SharedString>, cx: &mut Context<Self>) {
        self.display = display;
        cx.notify();
    }

    pub fn set_current(&mut self, current: Option<Keystroke>, cx: &mut Context<Self>) {
        self.current = current;
        self.display = None;
        cx.notify();
    }

    pub fn set_label(&mut self, label: impl Into<SharedString>) {
        self.label = label.into();
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = true;
        self.notice = None;
        self.taken = None;
        self.preview = SharedString::default();
        let field = cx.entity().downgrade();
        self._intercept = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let keystroke = event.keystroke.clone();
            let _ = field.update(cx, |field, cx| {
                if field.recording && field.focus.is_focused(window) {
                    if keystroke.key != "tab" || !bare(&keystroke) {
                        cx.stop_propagation();
                    }
                    field.record(keystroke, cx);
                }
            });
        }));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn record(&mut self, keystroke: Keystroke, cx: &mut Context<Self>) {
        if keystroke.key == "enter" && bare(&keystroke) && self.taken.is_some() {
            self.reassign(cx);
            return;
        }
        if keystroke.key == "escape" || (keystroke.key == "tab" && bare(&keystroke)) {
            self.stop(cx);
            return;
        }
        if matches!(keystroke.key.as_str(), "backspace" | "delete") && bare(&keystroke) {
            self.current = None;
            self.display = None;
            self.stop(cx);
            cx.emit(ShortcutEvent::Disable);
            return;
        }
        self.preview = crate::keycap::keystroke_label(
            &Keystroke {
                key: if MODIFIER_KEYS.contains(&keystroke.key.as_str()) {
                    String::new()
                } else {
                    keystroke.key.clone()
                },
                ..keystroke.clone()
            },
            cfg!(target_os = "macos"),
        )
        .into();
        if !recordable(&keystroke) {
            cx.notify();
            return;
        }
        let keystroke = Keystroke {
            key_char: None,
            ..keystroke
        };
        self.taken = None;
        match (self.validate)(&keystroke) {
            Ok(()) => {
                self.current = Some(keystroke.clone());
                self.display = None;
                self.stop(cx);
                cx.emit(ShortcutEvent::Record(keystroke));
            }
            Err(reject) => {
                self.notice = Some(match &reject {
                    Reject::Reserved => "That shortcut is reserved".into(),
                    Reject::Conflict(owner) => format!("Already used by {owner}").into(),
                });
                if matches!(reject, Reject::Conflict(_)) {
                    self.taken = Some(keystroke);
                }
                cx.emit(ShortcutEvent::Reject(reject));
                cx.notify();
            }
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.recording = false;
        self.taken = None;
        self._intercept = None;
        cx.notify();
    }
}

impl Render for ShortcutField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._focus.is_empty() {
            self._focus.push(
                cx.on_focus(&self.focus.clone(), window, |field, window, cx| {
                    field.start(window, cx)
                }),
            );
            self._focus
                .push(cx.on_blur(&self.focus.clone(), window, |field, _, cx| field.stop(cx)));
        }
        let look = &self.look;
        let id = self.id.clone();
        let body = if self.recording {
            div()
                .text_color(look.muted)
                .child(self.notice.clone().unwrap_or_else(|| {
                    if self.preview.is_empty() {
                        "Record…".into()
                    } else {
                        self.preview.clone()
                    }
                }))
                .into_any_element()
        } else {
            match &self.current {
                Some(keystroke) => match &self.display {
                    Some(display) => {
                        Keycap::text(display.clone(), look.keycap.clone()).into_any_element()
                    }
                    None => Keycap::new(keystroke, look.keycap.clone()).into_any_element(),
                },
                None => div()
                    .text_color(look.muted)
                    .child("Disabled")
                    .into_any_element(),
            }
        };
        div()
            .id(id.clone())
            .debug_selector(|| id.to_string())
            .named(Role::TextInput, self.label.clone())
            .aria_value(self.display_value())
            .relative()
            .children(crate::locator::locator(
                cx,
                crate::locator::Target::Field,
                Some(id.clone()),
                self.label.clone(),
            ))
            .track_focus(&self.focus)
            .h(look.height)
            .flex()
            .items_center()
            .gap(px(6.))
            .px(look.padding_x)
            .overflow_hidden()
            .whitespace_nowrap()
            .rounded(look.radius)
            .border_1()
            .border_color(if self.recording {
                look.recording_border
            } else {
                look.border
            })
            .bg(look.fill)
            .text_step(look.text_size)
            .text_color(look.ink)
            .cursor_pointer()
            .child(body)
            .on_modifiers_changed(cx.listener(
                |field, event: &gpui::ModifiersChangedEvent, _, cx| {
                    if field.recording {
                        field.preview = crate::keycap::keystroke_label(
                            &Keystroke {
                                modifiers: event.modifiers,
                                key: String::new(),
                                key_char: None,
                            },
                            cfg!(target_os = "macos"),
                        )
                        .into();
                        cx.notify();
                    }
                },
            ))
            .when(!self.recording, |field| {
                field.on_click(cx.listener(|field, _, window, cx| field.start(window, cx)))
            })
    }
}
