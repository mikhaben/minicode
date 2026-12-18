use gpui::{AnyElement, Context, IntoElement, div, prelude::*, px};
use minicode_ui::popover::{Align, Anchor, PopoverOptions};
use minicode_ui::theme;

use super::SettingsView;
use crate::settings::search;
use minicode_ui::type_scale::{PX_11, TypeScaled};

pub(super) fn section_label(page: &str) -> &'static str {
    super::super::sections::label(page)
}

impl SettingsView {
    pub(super) fn bind_search(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        if self._search_changed.is_some() {
            return;
        }
        self._search_changed = Some(cx.subscribe_in(
            &self.search,
            window,
            |view, _, event: &minicode_ui::FieldEvent, window, cx| {
                match event {
                    minicode_ui::FieldEvent::Changed => {
                        view.search_active = 0;
                        view.search_activity.pointer();
                        let expanded = !view.search.read(cx).text().trim().is_empty();
                        view.search
                            .update(cx, |field, cx| field.set_combobox(expanded, cx));
                    }
                    minicode_ui::FieldEvent::Submit if view.choose_search(cx) => {
                        window.focus(&view.focus, cx);
                    }
                    _ => {}
                }
                cx.notify();
            },
        ));
    }

    pub(super) fn choose_search(&mut self, cx: &mut Context<Self>) -> bool {
        let results = search::search(self.search.read(cx).text());
        if let Some(result) = results.get(self.search_active) {
            self.go(*result, cx);
            true
        } else {
            false
        }
    }

    pub(super) fn go(&mut self, result: search::Result, cx: &mut Context<Self>) {
        self.reveal.targets.borrow_mut().clear();
        self.reveal.selected.set(result.setting);
        self.reveal.since.set(Some(cx.background_executor().now()));
        self.select(result.page.into(), cx);
        if let Some(page) = &self.appearance {
            page.update(cx, |_, cx| cx.notify());
        }
        self.pending_scroll = result.setting.is_some();
        self.search.update(cx, |field, cx| field.set_text("", cx));
        self.reveal_timer = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(minicode_ui::reveal_light::REVEAL_LIGHT)
                .await;
            let _ = view.update(cx, |view, cx| {
                view.reveal.selected.set(None);
                view.reveal.since.set(None);
                view.pending_scroll = false;
                if let Some(page) = &view.appearance {
                    page.update(cx, |_, cx| cx.notify());
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn scroll_to_revealed(&mut self) {
        self.pending_scroll = false;
        if let Some(target) = self.revealed_target() {
            let offset = self.scroll.offset();
            let delta = target.center().y - self.scroll.bounds().center().y;
            self.scroll.set_offset(gpui::point(
                offset.x,
                (offset.y - delta).clamp(-self.scroll.max_offset().y, px(0.)),
            ));
        }
    }

    pub(super) fn revealed_target(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        let id = self.reveal.selected.get()?;
        let targets = self.reveal.targets.borrow();
        targets
            .get(id)
            .or_else(|| {
                if id.starts_with("background-") {
                    targets.get("chat-background")
                } else if id.starts_with("worktree-") {
                    targets.get("worktree-naming")
                } else {
                    None
                }
            })
            .and_then(|slot| slot.bounds())
    }

    pub(super) fn render_search(&self, cx: &Context<Self>) -> AnyElement {
        let results = search::search(self.search.read(cx).text());
        let open = !self.search.read(cx).text().trim().is_empty();
        let look = *theme(cx);
        let popup = open.then(|| {
            let weak = cx.weak_entity();
            let keys = results
                .iter()
                .map(|result| {
                    gpui::SharedString::from(format!("{}:{:?}", result.page, result.setting))
                })
                .collect();
            let list = if results.is_empty() {
                minicode_ui::menu::picker::picker_panel()
                    .child(minicode_ui::menu::picker::picker_empty(
                        "No matching settings",
                        &look,
                    ))
                    .into_any_element()
            } else {
                let owner = cx.weak_entity();
                minicode_ui::menu::picker::PickerList::new(
                    "setting-results-list",
                    keys,
                    Some(self.search_active),
                    px(30.),
                    move |index, _, cx| {
                        owner
                            .update(cx, |view, cx| {
                                let result = results[index];
                                let section = if result.setting.is_some() {
                                    section_label(result.page)
                                } else {
                                    "Page"
                                };
                                minicode_ui::menu::picker::picker_line_row(
                                    ("settings-result", index),
                                    gpui::Role::ListBoxOption,
                                    format!("{} {section}", result.label),
                                    view.search_activity.lit(index == view.search_active),
                                    &look,
                                )
                                .aria_selected(index == view.search_active)
                                .child(minicode_ui::menu::picker::picker_mark(
                                    minicode_ui::Icon::new(
                                        minicode_ui::HugeIcon::Search,
                                        px(16.),
                                        look.text_tertiary,
                                    ),
                                ))
                                .child(minicode_ui::menu::picker::picker_label(result.label))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_step(PX_11)
                                        .text_color(look.text_faint)
                                        .child(section),
                                )
                                .child(minicode_ui::menu::picker::picker_check(false, &look))
                                .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                                    if *hovered
                                        && (view.search_activity.pointer()
                                            || view.search_active != index)
                                    {
                                        view.search_active = index;
                                        cx.notify();
                                    }
                                }))
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.go(result, cx);
                                    window.focus(&view.focus, cx);
                                }))
                                .into_any_element()
                            })
                            .unwrap_or_else(|_| div().into_any_element())
                    },
                )
                .named(gpui::Role::ListBox, "Settings search results")
                .into_any_element()
            };
            minicode_ui::menu::picker::picker_popover(
                "settings-search-results",
                Anchor::Slot(self.search_anchor.clone()),
            )
            .options(PopoverOptions {
                width: Some(px(300.)),
                max_height: Some(px(320.)),
                align: Align::End,
                ..Default::default()
            })
            .on_dismiss(move |_, _, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.search.update(cx, |field, cx| field.set_text("", cx))
                });
            })
            .child(list)
        });
        div()
            .relative()
            .w(px(192.))
            .child(self.search_anchor.probe())
            .child(
                minicode_ui::TextInput::new(
                    "settings-search-input",
                    self.search.clone(),
                    minicode_ui::InputLook {
                        padding_right: if open { px(24.) } else { px(8.) },
                        ..minicode_ui::InputLook::minicode(&look)
                    },
                )
                .icon(minicode_ui::HugeIcon::Search),
            )
            .when(open, |view| {
                view.child(
                    div()
                        .absolute()
                        .right(px(8.))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .child(
                            minicode_ui::IconButton::new(
                                "clear-settings-search",
                                minicode_ui::LucideIcon::X,
                                px(12.),
                                "Clear settings search",
                            )
                            .size(minicode_ui::IconButtonSize::Tiny)
                            .on_click(cx.listener(
                                |view, _, window, cx| {
                                    view.search.update(cx, |field, cx| field.set_text("", cx));
                                    use gpui::Focusable;
                                    window.focus(&view.search.read(cx).focus_handle(cx), cx);
                                },
                            )),
                        ),
                )
            })
            .children(popup)
            .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                let count = search::search(view.search.read(cx).text()).len();
                match event.keystroke.key.as_str() {
                    "down" => {
                        view.search_activity.navigation();
                        view.search_active = (view.search_active + 1).min(count.saturating_sub(1))
                    }
                    "up" => {
                        view.search_activity.navigation();
                        view.search_active = view.search_active.saturating_sub(1);
                    }
                    "enter" if !view.search.read(cx).text().is_empty() => {
                        if view.choose_search(cx) {
                            window.focus(&view.focus, cx);
                        }
                    }
                    "escape" if !view.search.read(cx).text().is_empty() => {
                        view.search.update(cx, |field, cx| field.set_text("", cx));
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
