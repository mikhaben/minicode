use gpui::{AnyElement, Context, IntoElement, Role, Toggled, div, prelude::*, px};
use minicode_theme::{MiniMode, MiniTokens};
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Toggle, ToggleLook};
use serde::{Deserialize, Serialize};

use super::cells::{cell, cell_text, end, group as cell_group};
use super::{Settings, ui};
use crate::pressable::Pressable;
use minicode_ui::type_scale::{PX_14, TypeScaled};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FeedWidth {
    #[default]
    Normal,
    Wide,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SideChats {
    Columns,
    #[default]
    Tabs,
}

fn sketch(look: &MiniTokens, wide: bool, columns: bool, tabs: bool) -> gpui::Div {
    let mut picture = div()
        .w_full()
        .h(px(118.))
        .flex_none()
        .relative()
        .overflow_hidden()
        .rounded(look.r_sm + px(2.))
        .bg(look.bg)
        .pt(px(26.))
        .px(px(10.))
        .pb(px(10.))
        .flex()
        .gap_1()
        .child(
            div()
                .absolute()
                .top(px(9.))
                .left(px(10.))
                .w(px(34.))
                .h(px(9.))
                .rounded_full()
                .bg(look.sunk),
        );
    if columns {
        for index in 0..3 {
            picture = picture.child(
                div()
                    .flex_1()
                    .when(index == 0, |pane| pane.flex_grow(2.))
                    .p(px(6.))
                    .rounded(look.r_xs - px(2.))
                    .bg(look.side)
                    .child(lines(look, false, 1., if index == 0 { 3 } else { 2 })),
            );
        }
    } else {
        if tabs {
            picture = picture
                .flex_col()
                .gap(px(10.))
                .child(div().flex().gap_1().children((0..4).map(|index| {
                    div()
                        .w(px(if index == 0 { 40. } else { 28. }))
                        .h(px(9.))
                        .rounded_full()
                        .bg(if index == 0 { look.ink3 } else { look.sunk })
                })));
        }
        picture = picture.child(
            lines(
                look,
                true,
                if tabs {
                    0.6
                } else if wide {
                    0.78
                } else {
                    0.48
                },
                if tabs { 3 } else { 4 },
            )
            .mx_auto(),
        );
    }
    picture
}

fn lines(look: &MiniTokens, user: bool, width: f32, count: usize) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(7.))
        .w(gpui::relative(width))
        .children((0..count).map(|index| {
            div()
                .h(px(7.))
                .flex_none()
                .rounded(look.r_xs - px(6.))
                .when(index == 1 && user, |line| {
                    line.w(gpui::relative(0.46)).self_end()
                })
                .when(index + 1 == count, |line| line.w(gpui::relative(0.6)))
                .bg(if index == 1 && user {
                    look.ink3
                } else {
                    look.sunk2
                })
        }))
}

pub(super) fn page(
    settings: &Settings,
    look: &MiniTokens,
    cx: &mut Context<Settings>,
) -> AnyElement {
    let mut themes = div()
        .id("themes")
        .named(Role::RadioGroup, "Theme")
        .flex()
        .gap_3();
    for (value, name, mode) in [
        (ThemeChoice::System, "System", None),
        (ThemeChoice::Light, "Light", Some(MiniMode::Day)),
        (ThemeChoice::Dark, "Dark", Some(MiniMode::Night)),
    ] {
        let palette = mode.map(minicode_theme::minibot_tokens);
        let picture = if let Some(palette) = palette {
            sketch(&palette, false, false, false)
        } else {
            div()
                .flex()
                .w_full()
                .h(px(118.))
                .flex_none()
                .overflow_hidden()
                .rounded(look.r_sm + px(2.))
                .child(
                    div().flex_1().min_w_0().child(
                        sketch(
                            &minicode_theme::minibot_tokens(MiniMode::Day),
                            true,
                            false,
                            false,
                        )
                        .rounded_none()
                        .rounded_tl(look.r_sm + px(2.))
                        .rounded_bl(look.r_sm + px(2.)),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        sketch(
                            &minicode_theme::minibot_tokens(MiniMode::Night),
                            true,
                            false,
                            false,
                        )
                        .rounded_none()
                        .rounded_tr(look.r_sm + px(2.))
                        .rounded_br(look.r_sm + px(2.)),
                    ),
                )
        };
        themes = themes.child(
            choice(
                format!("theme-{name}"),
                name,
                settings.preferences.theme == value,
                picture,
                look,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.save_device(|prefs| prefs.theme = value, cx);
            })),
        );
    }
    let mut widths = div()
        .id("feed-widths")
        .named(Role::RadioGroup, "Feed width")
        .flex()
        .gap_3();
    for (value, name) in [(FeedWidth::Normal, "Normal"), (FeedWidth::Wide, "Wide")] {
        widths = widths.child(
            choice(
                format!("feed-{name}"),
                name,
                settings.preferences.feed_width == value,
                sketch(look, value == FeedWidth::Wide, false, false),
                look,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.save_device(|prefs| prefs.feed_width = value, cx);
            })),
        );
    }
    let mut sides = div()
        .id("side-chats")
        .named(Role::RadioGroup, "Open side chats as")
        .flex()
        .gap_3();
    for (value, name) in [(SideChats::Columns, "Columns"), (SideChats::Tabs, "Tabs")] {
        sides = sides.child(
            choice(
                format!("side-{name}"),
                name,
                settings.preferences.side_chats == value,
                sketch(
                    look,
                    false,
                    value == SideChats::Columns,
                    value == SideChats::Tabs,
                ),
                look,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.save_device(|prefs| prefs.side_chats = value, cx);
            })),
        );
    }
    let entity = cx.entity();
    let auto_reveal = settings.preferences.reveal_unsupported_files;
    let files_group = cell_group(
        Some("Files".into()),
        vec![
            cell("reveal-unsupported-files-row", look)
                .child(cell_text(
                    "Reveal unsupported files automatically",
                    Some(
                        if cfg!(target_os = "macos") {
                            "Automatically reveal unsupported local binary files in Finder when opened from chat."
                        } else {
                            "Automatically reveal unsupported local binary files in your file manager when opened from chat."
                        }
                        .into(),
                    ),
                    look,
                ))
                .child(
                    end(look).child(
                        Toggle::new(
                            "reveal-unsupported-files",
                            "Reveal unsupported files automatically",
                            auto_reveal,
                            ToggleLook::minibot(look),
                        )
                        .on_change(move |on, _, cx| {
                            entity.update(cx, |this, cx| {
                                this.save_device(|prefs| prefs.reveal_unsupported_files = on, cx);
                            });
                        }),
                    ),
                ),
        ],
        look,
    );
    div()
        .flex()
        .flex_col()
        .gap_8()
        .child(ui::page_heading("Appearance", look).mb(px(-2.)))
        .child(ui::group("Theme", themes, look).gap_4())
        .child(ui::group("Feed width", widths, look).gap_4())
        .child(ui::group("Open side chats as", sides, look).gap_4())
        .child(files_group)
        .into_any_element()
}

fn choice(
    id: String,
    name: &'static str,
    checked: bool,
    picture: gpui::Div,
    look: &MiniTokens,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .pressable(look)
        .named(Role::RadioButton, name)
        .aria_toggled(if checked {
            Toggled::True
        } else {
            Toggled::False
        })
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .p_3()
        .pb_4()
        .rounded(look.r_lg)
        .bg(look.surface)
        .cursor_pointer()
        .hover(|style| style.bg(look.raised))
        .child(picture)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_1()
                .text_step(PX_14)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(
                    div()
                        .size(px(20.))
                        .flex_none()
                        .rounded_full()
                        .border(px(if checked { 6. } else { 1.5 }))
                        .border_color(if checked { look.accent } else { look.ink3 }),
                )
                .child(name),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(look.r_lg)
                .border(px(if checked { 2. } else { 1. }))
                .border_color(if checked { look.accent } else { look.line }),
        )
}

#[cfg(test)]
mod tests {
    use super::super::{DevicePreferences, DeviceStore};

    #[test]
    fn reveal_unsupported_files_defaults_off_and_round_trips_in_device_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = DeviceStore::new(dir.path());
        let defaults = store.read().expect("default prefs");
        assert!(!defaults.reveal_unsupported_files);
        let updated = DevicePreferences {
            reveal_unsupported_files: true,
            ..defaults
        };
        store.write(&updated).expect("write prefs");
        assert!(
            store
                .read()
                .expect("reloaded prefs")
                .reveal_unsupported_files
        );
    }
}
