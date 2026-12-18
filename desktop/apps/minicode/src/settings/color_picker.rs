use gpui::{
    Context, DispatchPhase, Entity, EventEmitter, IntoElement, MouseButton, Role, Subscription,
    Window, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::popover::AnchorSlot;
use minicode_ui::{Field, FieldEvent, FieldKind, theme};
use minicode_ui::{InputLook, TextInput};

fn selected_color(value: u32) -> gpui::Hsla {
    let hex = minicode_app_client::rules::appearance::HexColor::parse(&format!("#{value:06x}"))
        .expect("HSV colours have six hexadecimal digits");
    minicode_ui::paint_color(&minicode_app_client::rules::appearance::Paint::Custom(hex))
}

fn typed_hex(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::{Hsv, typed_hex};

    #[test]
    fn a_typed_accent_takes_six_digits_with_or_without_the_hash() {
        let hash = '#';
        assert_eq!(typed_hex(&format!("{hash}1a2b3c")), Some(0x1a2b3c));
        assert_eq!(typed_hex(" 1A2B3C "), Some(0x1a2b3c));
        assert_eq!(typed_hex(&format!("{hash}1a2b3")), None);
        assert_eq!(typed_hex("1a2b3c4"), None);
        assert_eq!(typed_hex("+1a2b3c"), None);
        assert_eq!(typed_hex("##1a2b3"), None);
    }

    #[test]
    fn accent_picker_hsv_roundtrip_keeps_each_theme_preset() {
        for color in minicode_theme::ACCENT_PRESETS
            .iter()
            .filter_map(|preset| preset.color)
        {
            let rgb = u32::from(color.r) << 16 | u32::from(color.g) << 8 | u32::from(color.b);
            assert_eq!(Hsv::from_hex(rgb).hex(), rgb);
        }
    }
}

pub struct Picked(pub u32);
#[derive(Clone, Copy)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}
impl Hsv {
    fn from_hex(color: u32) -> Self {
        let (r, g, b) = (
            ((color >> 16) & 255) as f32 / 255.,
            ((color >> 8) & 255) as f32 / 255.,
            (color & 255) as f32 / 255.,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let h = if delta == 0. {
            0.
        } else if max == r {
            ((g - b) / delta).rem_euclid(6.) / 6.
        } else if max == g {
            ((b - r) / delta + 2.) / 6.
        } else {
            ((r - g) / delta + 4.) / 6.
        };
        Self {
            h,
            s: if max == 0. { 0. } else { delta / max },
            v: max,
        }
    }
    fn hex(self) -> u32 {
        let c = self.v * self.s;
        let h = self.h * 6.;
        let x = c * (1. - (h.rem_euclid(2.) - 1.).abs());
        let m = self.v - c;
        let (r, g, b) = match h as usize {
            0 => (c, x, 0.),
            1 => (x, c, 0.),
            2 => (0., c, x),
            3 => (0., x, c),
            4 => (x, 0., c),
            _ => (c, 0., x),
        };
        (((r + m) * 255.).round() as u32) << 16
            | (((g + m) * 255.).round() as u32) << 8
            | ((b + m) * 255.).round() as u32
    }
}
pub struct ColorPicker {
    hsv: Hsv,
    hex: Entity<Field>,
    sv: AnchorSlot,
    hue: AnchorSlot,
    drag: Option<bool>,
    _change: Subscription,
}
impl EventEmitter<Picked> for ColorPicker {}
impl ColorPicker {
    pub fn new(color: u32, cx: &mut Context<Self>) -> Self {
        let hex = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Hex color");
            field.set_placeholder("#rrggbb", cx);
            field.set_text(format!("#{color:06x}"), cx);
            field
        });
        let change = cx.subscribe(&hex, |this, field, event: &FieldEvent, cx| {
            if *event != FieldEvent::Changed {
                return;
            }
            if let Some(color) = typed_hex(field.read(cx).text()) {
                this.hsv = Hsv::from_hex(color);
                cx.emit(Picked(color));
                cx.notify();
            }
        });
        Self {
            hsv: Hsv::from_hex(color),
            hex,
            sv: AnchorSlot::default(),
            hue: AnchorSlot::default(),
            drag: None,
            _change: change,
        }
    }
    #[cfg(test)]
    pub(crate) fn color(&self) -> u32 {
        self.hsv.hex()
    }

    pub fn set_color(&mut self, color: u32, cx: &mut Context<Self>) {
        self.hsv = Hsv::from_hex(color);
        let text = format!("#{color:06x}");
        if self.hex.read(cx).text() == text {
            return;
        }
        self.hex.update(cx, |field, cx| field.set_text(text, cx));
        cx.notify();
    }
    fn pick(&mut self, hue: bool, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = (if hue {
            self.hue.bounds()
        } else {
            self.sv.bounds()
        }) else {
            return;
        };
        let x =
            (f32::from(position.x - bounds.left()) / f32::from(bounds.size.width)).clamp(0., 1.);
        if hue {
            self.hsv.h = x.min(0.99999);
        } else {
            self.hsv.s = x;
            self.hsv.v = 1.
                - (f32::from(position.y - bounds.top()) / f32::from(bounds.size.height))
                    .clamp(0., 1.);
        }
        let color = self.hsv.hex();
        self.hex
            .update(cx, |field, cx| field.set_text(format!("#{color:06x}"), cx));
        cx.emit(Picked(color));
        cx.notify();
    }
}
impl gpui::Render for ColorPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *theme(cx);
        let weak = cx.weak_entity();
        let hue = Hsv {
            h: self.hsv.h,
            s: 1.,
            v: 1.,
        }
        .hex();
        let color = self.hsv.hex();
        let knob = || {
            div()
                .absolute()
                .size(px(14.))
                .rounded_full()
                .border_2()
                .border_color(selected_color(
                    Hsv {
                        h: 0.,
                        s: 0.,
                        v: 1.,
                    }
                    .hex(),
                ))
        };
        minicode_ui::menu::picker::picker_card()
            .id("custom-accent-picker")
            .debug_selector(|| "custom-accent-picker".into())
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let moving = weak.clone();
                        window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                let _ = moving.update(cx, |picker, cx| {
                                    if event.pressed_button != Some(MouseButton::Left) {
                                        picker.drag = None;
                                    } else if let Some(hue) = picker.drag {
                                        picker.pick(hue, event.position, cx);
                                    }
                                });
                            }
                        });
                        let released = weak.clone();
                        window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                let _ = released.update(cx, |picker, _| picker.drag = None);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .id("accent-sv")
                    .named(Role::Slider, "Saturation and brightness")
                    .relative()
                    .h(px(112.))
                    .w_full()
                    .rounded(RADIUS_DESKTOP.md)
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(
                            selected_color(
                                Hsv {
                                    h: 0.,
                                    s: 0.,
                                    v: 1.,
                                }
                                .hex(),
                            ),
                            0.,
                        ),
                        linear_color_stop(selected_color(hue), 1.),
                    ))
                    .child(self.sv.probe())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(RADIUS_DESKTOP.md)
                            .bg(linear_gradient(
                                180.,
                                linear_color_stop(gpui::transparent_black(), 0.),
                                linear_color_stop(
                                    selected_color(
                                        Hsv {
                                            h: 0.,
                                            s: 0.,
                                            v: 0.,
                                        }
                                        .hex(),
                                    ),
                                    1.,
                                ),
                            )),
                    )
                    .child(
                        knob()
                            .left(gpui::relative(self.hsv.s))
                            .top(gpui::relative(1. - self.hsv.v))
                            .ml(px(-7.))
                            .mt(px(-7.))
                            .bg(selected_color(color)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            this.drag = Some(false);
                            this.pick(false, event.position, cx);
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(
                div()
                    .id("accent-hue")
                    .named(Role::Slider, "Hue")
                    .relative()
                    .mt_2()
                    .h(px(12.))
                    .w_full()
                    .child(self.hue.probe())
                    .child(
                        div()
                            .size_full()
                            .rounded_full()
                            .overflow_hidden()
                            .flex()
                            .children((0..6).map(|i| {
                                div().flex_1().h_full().bg(linear_gradient(
                                    90.,
                                    linear_color_stop(
                                        selected_color(
                                            Hsv {
                                                h: i as f32 / 6.,
                                                s: 1.,
                                                v: 1.,
                                            }
                                            .hex(),
                                        ),
                                        0.,
                                    ),
                                    linear_color_stop(
                                        selected_color(
                                            Hsv {
                                                h: (i + 1) as f32 / 6.,
                                                s: 1.,
                                                v: 1.,
                                            }
                                            .hex(),
                                        ),
                                        1.,
                                    ),
                                ))
                            })),
                    )
                    .child(
                        knob()
                            .top(px(-1.))
                            .left(gpui::relative(self.hsv.h))
                            .ml(px(-7.))
                            .bg(selected_color(hue)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            this.drag = Some(true);
                            this.pick(true, event.position, cx);
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(28.))
                            .flex_shrink_0()
                            .rounded(RADIUS_DESKTOP.md)
                            .border_1()
                            .border_color(look.stroke_control)
                            .bg(selected_color(color)),
                    )
                    .child(
                        div().flex_1().min_w_0().child(TextInput::new(
                            "color-picker-hex",
                            self.hex.clone(),
                            InputLook {
                                font: Some(minicode_ui::font::mono_family(cx)),
                                ..InputLook::minicode(&look)
                                    .padded(px(8.), px(4.))
                                    .radius(RADIUS_DESKTOP.md)
                                    .fill(look.fill_subtle)
                            },
                        )),
                    ),
            )
    }
}
