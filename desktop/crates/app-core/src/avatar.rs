use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedUri,
    Styled, StyledImage, div, px,
};
use minicode_app_client::rules::inbox_media::{initial, media_key};
use minicode_theme::Theme;
use minicode_ui::photos::resource_img;

pub fn avatar(name: &str, url: &str, size: f32, font: f32, theme: &Theme) -> AnyElement {
    avatar_or_text(initial(name), url, size, font, theme)
}

pub fn avatar_or_text(
    initial: String,
    url: &str,
    size: f32,
    font: f32,
    theme: &Theme,
) -> AnyElement {
    let fallback = {
        let theme = *theme;
        move || {
            div()
                .debug_selector(|| "inbox-avatar-initial".into())
                .flex()
                .flex_none()
                .size(px(size))
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.fill_selected)
                .text_size(px(font))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .child(initial.clone())
                .into_any_element()
        }
    };
    let url = media_key(url);
    if url.is_empty() {
        return fallback();
    }
    resource_img(gpui::Resource::Uri(SharedUri::from(url.to_owned())))
        .debug_selector(|| "inbox-avatar-image".into())
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(theme.fill_control)
        .object_fit(ObjectFit::Cover)
        .with_fallback(fallback)
        .into_any_element()
}
