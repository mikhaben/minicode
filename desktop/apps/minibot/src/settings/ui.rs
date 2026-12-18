use std::sync::Arc;

use gpui::{
    AnyElement, Div, Hsla, Image, ImageFormat, IntoElement, SharedString, div, img, prelude::*, px,
};
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, PX_13, PX_20, PX_32, TypeScaled};
use minicode_ui::{Icon, LucideIcon};

struct Tip {
    text: gpui::SharedString,
    look: MiniTokens,
}

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(360.))
            .px_3()
            .py_2()
            .rounded(self.look.r_sm)
            .bg(self.look.overlay)
            .text_color(self.look.ink2)
            .text_step(PX_12)
            .child(self.text.clone())
    }
}

pub fn tooltip<T: Into<gpui::SharedString>>(
    text: T,
    look: &MiniTokens,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + use<T> {
    use gpui::AppContext;
    let text = text.into();
    let look = look.clone();
    move |_, cx| {
        cx.new(|_| Tip {
            text: text.clone(),
            look: look.clone(),
        })
        .into()
    }
}

pub fn mark(id: &str, ink: Hsla, size: f32) -> AnyElement {
    let bytes: &[u8] = match id {
        "claude" => {
            include_bytes!("../../../../crates/ui/assets/providers/claude.svg")
        }
        "codex" => include_bytes!("../../../../crates/ui/assets/providers/codex.svg"),
        "opencode" => {
            include_bytes!("../../../../crates/ui/assets/providers/opencode.svg")
        }
        "pi" => include_bytes!("../../../../crates/ui/assets/providers/pi.svg"),
        "antigravity" => {
            include_bytes!("../../../../crates/ui/assets/providers/antigravity.svg")
        }
        _ => return div().into_any_element(),
    };
    let rgb = ink.to_rgb();
    let color = format!(
        "#{:02x}{:02x}{:02x}",
        (rgb.r * 255.).round() as u8,
        (rgb.g * 255.).round() as u8,
        (rgb.b * 255.).round() as u8
    );
    let bytes = String::from_utf8_lossy(bytes)
        .replace("currentColor", &color)
        .into_bytes();
    img(Arc::new(Image::from_bytes(ImageFormat::Svg, bytes)))
        .size(px(size))
        .into_any_element()
}

pub fn state(
    id: &'static str,
    title: impl Into<String>,
    detail: Option<String>,
    look: &MiniTokens,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .p_8()
        .text_center()
        .text_color(look.ink)
        .child(Icon::new(LucideIcon::CircleAlert, px(28.), look.ink3))
        .child(
            div()
                .text_step(PX_20)
                .font_family(look.font_display)
                .child(title.into()),
        )
        .children(detail.map(|detail| div().text_color(look.ink2).child(detail)))
        .into_any_element()
}

pub fn reading(id: impl Into<SharedString>, label: String, look: &MiniTokens) -> AnyElement {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(gpui::Role::Status, label)
        .flex()
        .flex_col()
        .gap_3()
        .children((0..3).map(|_| div().h(px(52.)).rounded(look.r_lg).bg(look.sunk)))
        .into_any_element()
}

pub fn page_heading(title: impl Into<SharedString>, look: &MiniTokens) -> Div {
    div()
        .text_step(PX_32.with_leading(1.1))
        .font_family(look.font_display)
        .font_weight(look.display_weight)
        .letter_spacing(PX_32.tracking(look.display_track_em))
        .text_color(look.ink)
        .child(title.into())
}

pub fn caption(title: impl Into<SharedString>, look: &MiniTokens) -> Div {
    div()
        .px_2()
        .text_step(PX_13)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(look.ink3)
        .child(title.into())
}

pub fn group(title: &'static str, content: impl IntoElement, look: &MiniTokens) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(caption(title, look))
        .child(content)
}
