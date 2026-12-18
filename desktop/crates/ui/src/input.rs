use gpui::{
    AnyElement, App, ElementId, Entity, Focusable, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, OPACITY, RADIUS_DESKTOP, Theme};

use crate::a11y::Named;
use crate::field::{Field, FieldKind};
use crate::focus::Reachable;
use crate::icon::{Glyph, HugeIcon, Icon};
use crate::type_scale::{PX_12, PX_15, TextStep, TypeScaled};

#[derive(Clone, Debug, PartialEq)]
pub struct InputLook {
    pub height: Option<Pixels>,
    pub radius: Pixels,
    pub fill: Option<Hsla>,
    pub border: Option<Hsla>,
    pub focus_border: Option<Hsla>,
    pub invalid_border: Hsla,
    pub padding_left: Pixels,
    pub padding_right: Pixels,
    pub padding_y: Pixels,
    pub gap: Pixels,
    pub text_size: TextStep,
    pub font: Option<SharedString>,
    pub ink: Hsla,
    pub muted: Hsla,
    pub icon: Pixels,
    pub disabled_opacity: f32,
}

impl InputLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            height: Some(px(28.)),
            radius: RADIUS_DESKTOP.sm,
            fill: None,
            border: Some(theme.stroke_control),
            focus_border: Some(theme.stroke_strong),
            invalid_border: theme.failed.opacity(0.6),
            padding_left: px(8.),
            padding_right: px(8.),
            padding_y: px(0.),
            gap: px(8.),
            text_size: PX_12,
            font: None,
            ink: theme.text,
            muted: theme.text_tertiary,
            icon: px(14.),
            disabled_opacity: OPACITY.disabled,
        }
    }

    pub fn dialog(theme: &Theme) -> Self {
        Self {
            height: Some(px(34.)),
            radius: RADIUS_DESKTOP.md,
            fill: Some(theme.scrim),
            focus_border: Some(theme.accent.opacity(0.6)),
            padding_left: px(11.),
            padding_right: px(11.),
            gap: px(10.),
            disabled_opacity: 0.55,
            ..Self::minicode(theme)
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            height: Some(px(44.)),
            radius: tokens.r,
            fill: Some(tokens.sunk),
            border: None,
            focus_border: None,
            invalid_border: tokens.attn,
            padding_left: px(14.),
            padding_right: px(14.),
            padding_y: px(0.),
            gap: px(10.),
            text_size: PX_15,
            font: None,
            ink: tokens.ink,
            muted: tokens.ink3,
            icon: px(16.),
            disabled_opacity: OPACITY.disabled,
        }
    }

    pub fn padded(self, padding_x: Pixels, padding_y: Pixels) -> Self {
        Self {
            height: None,
            padding_left: padding_x,
            padding_right: padding_x,
            padding_y,
            ..self
        }
    }

    pub fn height(self, height: Pixels) -> Self {
        Self {
            height: Some(height),
            ..self
        }
    }

    pub fn padding_x(self, padding: Pixels) -> Self {
        Self {
            padding_left: padding,
            padding_right: padding,
            ..self
        }
    }

    pub fn radius(self, radius: Pixels) -> Self {
        Self { radius, ..self }
    }

    pub fn fill(self, fill: Hsla) -> Self {
        Self {
            fill: Some(fill),
            ..self
        }
    }

    pub fn text(self, text_size: TextStep) -> Self {
        Self { text_size, ..self }
    }

    pub fn font(self, font: impl Into<SharedString>) -> Self {
        Self {
            font: Some(font.into()),
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RevealLook {
    pub inset: Pixels,
    pub size: Pixels,
    pub radius: Pixels,
    pub icon: Pixels,
    pub ink: Hsla,
    pub hover_fill: Hsla,
    pub hover_ink: Hsla,
}

impl RevealLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            inset: px(4.),
            size: px(24.),
            radius: RADIUS_DESKTOP.sm,
            icon: px(14.),
            ink: theme.text_tertiary,
            hover_fill: theme.fill_control,
            hover_ink: theme.text,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            inset: px(9.),
            size: px(36.),
            radius: px(999.),
            icon: px(19.),
            ink: tokens.ink3,
            hover_fill: tokens.sunk2,
            hover_ink: tokens.ink,
        }
    }
}

pub fn secret_field(cx: &mut gpui::Context<Field>) -> Field {
    let mut field = Field::new(FieldKind::SingleLine, cx);
    field.set_masked(true, cx);
    field
}

#[derive(IntoElement)]
pub struct TextInput {
    id: ElementId,
    field: Entity<Field>,
    look: InputLook,
    width: Option<Pixels>,
    min_height: Option<Pixels>,
    max_height: Option<Pixels>,
    icon: Option<Glyph>,
    suffix: Option<SharedString>,
    trailing: Option<AnyElement>,
    secure: Option<(SharedString, RevealLook)>,
    invalid: bool,
    disabled: bool,
}

impl TextInput {
    pub fn new(id: impl Into<ElementId>, field: Entity<Field>, look: InputLook) -> Self {
        Self {
            id: id.into(),
            field,
            look,
            width: None,
            min_height: None,
            max_height: None,
            icon: None,
            suffix: None,
            trailing: None,
            secure: None,
            invalid: false,
            disabled: false,
        }
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn height_range(mut self, min: Pixels, max: Pixels) -> Self {
        self.min_height = Some(min);
        self.max_height = Some(max);
        self
    }

    pub fn icon(mut self, glyph: impl Into<Glyph>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    pub fn suffix(mut self, suffix: impl Into<SharedString>) -> Self {
        self.suffix = Some(suffix.into());
        self
    }

    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    pub fn secure(mut self, noun: impl Into<SharedString>, look: RevealLook) -> Self {
        self.secure = Some((noun.into(), look));
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for TextInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look;
        let focus = self.field.focus_handle(cx);
        let border = if self.invalid {
            Some(look.invalid_border)
        } else if focus.is_focused(window) {
            look.focus_border.or(look.border)
        } else {
            look.border
        };
        let id = self.id;
        let selector = id.to_string();
        let padding_right = self
            .secure
            .as_ref()
            .map_or(look.padding_right, |(_, reveal)| reveal.inset);
        let reveal = self.secure.map(|(noun, reveal)| {
            reveal_toggle(
                &selector,
                noun,
                reveal,
                &self.field,
                look.focus_border.unwrap_or(look.ink),
                self.disabled,
                cx,
            )
        });
        div()
            .id(id)
            .debug_selector(move || selector)
            .relative()
            .flex()
            .items_center()
            .when_some(look.height, |frame, height| frame.h(height))
            .when_some(self.min_height, |frame, height| frame.min_h(height))
            .when_some(self.max_height, |frame, height| {
                frame.max_h(height).overflow_hidden()
            })
            .map(|frame| match self.width {
                Some(width) => frame.flex_none().w(width),
                None => frame.w_full(),
            })
            .gap(look.gap)
            .pl(look.padding_left)
            .pr(padding_right)
            .rounded(look.radius)
            .when_some(look.fill, |frame, fill| frame.bg(fill))
            .when_some(border, |frame, border| {
                frame.border_1().border_color(border)
            })
            .text_step(look.text_size)
            .text_color(look.ink)
            .when_some(look.font.clone(), |frame, font| frame.font_family(font))
            .when(self.disabled, |frame| frame.opacity(look.disabled_opacity))
            .when(!self.disabled, |frame| {
                frame
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        focus.focus(window, cx)
                    })
            })
            .when_some(self.icon, |frame, glyph| {
                frame.child(Icon::new(glyph, look.icon, look.muted))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(look.height.is_none(), |text| text.py(look.padding_y))
                    .child(self.field),
            )
            .when_some(self.suffix, |frame, suffix| {
                frame.child(div().flex_none().text_color(look.muted).child(suffix))
            })
            .children(self.trailing)
            .children(reveal)
    }
}

fn reveal_toggle(
    id: &str,
    noun: SharedString,
    look: RevealLook,
    field: &Entity<Field>,
    focus_ring: Hsla,
    disabled: bool,
    cx: &App,
) -> AnyElement {
    let shown = !field.read(cx).is_masked();
    let field = field.clone();
    let (hover_fill, hover_ink) = (look.hover_fill, look.hover_ink);
    let group = SharedString::from(format!("{id}-reveal-group"));
    let selector = format!("{id}-reveal");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .named(
            Role::Button,
            SharedString::from(format!("{} {noun}", if shown { "Hide" } else { "Show" })),
        )
        .aria_toggled(if shown {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .when(!disabled, |toggle| {
            toggle.reachable(gpui::Outline {
                width: crate::focus::RING_WIDTH,
                offset: px(0.),
                color: focus_ring,
            })
        })
        .flex_none()
        .size(look.size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(look.radius)
        .group(group.clone())
        .child(
            Icon::new(
                if shown {
                    HugeIcon::EyeOff
                } else {
                    HugeIcon::Eye
                },
                look.icon,
                look.ink,
            )
            .group_hover_color(group, hover_ink),
        )
        .map(|toggle| {
            if disabled {
                toggle.opacity(OPACITY.disabled)
            } else {
                toggle
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_fill))
                    .on_click(move |_, _, cx| {
                        field.update(cx, |field, cx| {
                            let masked = field.is_masked();
                            field.set_masked(!masked, cx);
                        })
                    })
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, Context, Focusable, Render, TestAppContext};

    struct Host(Entity<Field>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let look = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
            div().w(px(300.)).on_key_down(crate::focus::traverse).child(
                TextInput::new("secret", self.0.clone(), InputLook::dialog(&look))
                    .secure("password", RevealLook::minicode(&look)),
            )
        }
    }

    #[gpui::test]
    fn tab_reaches_the_secret_eye_and_enter_shows_and_hides_without_changing_text(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            crate::field::bind_keys(cx);
            let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
            cx.set_global(crate::field::FieldColors {
                placeholder: theme.text_faint,
                selection: theme.accent_soft,
                caret: theme.text,
            });
        });
        let field = cx.new(secret_field);
        field.update(cx, |field, cx| field.set_text("synthetic-password", cx));
        let (_, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            Host(field.clone())
        });
        cx.update(|window, cx| field.focus_handle(cx).focus(window, cx));
        cx.simulate_a11y_activation();
        cx.run_until_parked();
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        let focused = cx.update(|window, _| {
            crate::a11y::Tree::read(window)
                .expect("the rendered secret field has an accessibility tree")
                .focused()
                .map(|control| control.name)
        });
        assert_eq!(focused.as_deref(), Some("Show password"));
        for masked in [false, true] {
            cx.simulate_keystrokes("enter");
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").expect("Enter is a valid key"),
            });
            cx.run_until_parked();
            field.read_with(cx, |field, _| {
                assert_eq!(field.is_masked(), masked);
                assert_eq!(field.text(), "synthetic-password");
            });
        }
    }
}
