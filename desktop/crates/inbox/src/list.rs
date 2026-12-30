use std::hash::{Hash, Hasher};
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext, ClickEvent, Context, CursorStyle, DragMoveEvent, Empty,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, StyleRefinement, Styled,
    Window, canvas, div, list, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox::{
    InboxSource, empty_list_text, errors_by_source, item_key, provider_error_text, visible_sources,
};
use minicode_app_client::rules::inbox_start::matches_linked;
use minicode_app_core::titlebar::TitlebarDrag;
use minicode_connection::minicode_protocol::inbox::InboxItem;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::forge_mark;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::{Row, RowList};
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::theme::theme;

use crate::card::{self, CardState, card};
use crate::{Inbox, Menu};
use minicode_source_control::changes::spinner;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, PX_13, TextStep, TypeScaled};

pub const NO_SOURCES: &str = "Add a connection to start using the Inbox.";
pub const ADD_CONNECTION: &str = "Add connection";
pub const CONNECT_LABEL: &str = "Connect an inbox source";
pub const LOAD_MORE: &str = "Load more";
pub const CAPPED: &str = "GitHub shows the newest 1,000. Narrow with filters to see older ones.";
pub const NO_ITEMS: &str = "No inbox items.";
pub const SELECT_ITEM: &str = "Select an inbox item";
const HEADER: f32 = 40.;
const TITLE_X: f32 = 12.;
const ROW: f32 = 36.;
const TAB: f32 = 24.;
const TOOL: f32 = 24.;
const TEXT: TextStep = PX_12;
const SASH: f32 = 6.;

#[derive(Clone, Copy)]
struct ListSash;

impl Render for ListSash {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

fn tool(
    id: &'static str,
    label: &'static str,
    selected: bool,
    disabled: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.fill_control;
    let ink = theme.text;
    div()
        .id(id)
        .named(Role::Button, label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(TOOL))
        .rounded(RADIUS_DESKTOP.sm)
        .text_color(theme.text_tertiary)
        .when(selected, |tool| {
            tool.bg(theme.fill_selected).text_color(theme.text)
        })
        .when(!disabled, |tool| {
            tool.cursor_pointer()
                .tooltip(minicode_ui::tooltip::tooltip(label))
                .hover(move |tool| tool.bg(hover).text_color(ink))
        })
}

fn note(text: impl Into<SharedString>, ink: gpui::Hsla) -> gpui::Div {
    div()
        .px(px(12.))
        .py(px(8.))
        .text_step(TEXT)
        .text_color(ink)
        .child(text.into())
}

const CARD_OVERDRAW: gpui::Pixels = px(240.);

pub(super) fn card_list() -> RowList<String> {
    RowList::with_uniform_item_height(CARD_OVERDRAW, px(card::ESTIMATED_HEIGHT))
}

fn card_signature(item: &InboxItem) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    (
        &item.title,
        &item.state,
        item.draft,
        item.kind.as_str(),
        &item.attention_reason,
        &item.project_path,
        &item.repo,
    )
        .hash(&mut hasher);
    for label in &item.labels {
        label.name.hash(&mut hasher);
    }
    hasher.finish()
}

impl Inbox {
    fn sync_list(&mut self, visible: &[InboxItem], footer: bool) {
        let rows = visible
            .iter()
            .map(|item| Row {
                key: item_key(item),
                signature: card_signature(item),
            })
            .chain(footer.then(|| Row {
                key: String::from("\u{0}footer"),
                signature: 0,
            }))
            .collect::<Vec<_>>();
        if self.list.rows() != rows.as_slice() {
            self.list.sync(rows);
        }
    }

    fn source_tab(
        &self,
        source: InboxSource,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.source == source;
        let hover = theme.fill_subtle;
        let ink = theme.text;
        div()
            .id(SharedString::from(format!(
                "inbox-source-{}",
                source.as_str()
            )))
            .named(Role::Tab, source.label())
            .flex()
            .flex_1()
            .min_w_0()
            .h(px(TAB))
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.sm)
            .px(px(8.))
            .text_step(TEXT)
            .cursor_pointer()
            .map(|tab| {
                if selected {
                    tab.bg(theme.fill_selected).text_color(theme.text)
                } else {
                    tab.text_color(theme.text_tertiary)
                        .hover(move |tab| tab.bg(hover).text_color(ink))
                }
            })
            .reachable(minicode_outline(theme))
            .on_click(cx.listener(move |inbox, _, _, cx| inbox.set_source(source, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(forge_mark(
                        source.as_str(),
                        px(14.),
                        if selected {
                            theme.text
                        } else {
                            theme.text_tertiary
                        },
                    ))
                    .child(source.label()),
            )
    }

    fn render_sources(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let visible = visible_sources(self.connections);
        let open = self.menu == Some(Menu::Connect);
        let hover = theme.fill_subtle;
        let ink = theme.text;
        let grow = visible.len() as f32;
        let tabs = (!visible.is_empty()).then(|| {
            div()
                .id("inbox-sources")
                .named(Role::TabList, "Inbox source")
                .flex()
                .min_w_0()
                .flex_basis(px(0.))
                .map(move |mut tabs| {
                    tabs.style().flex_grow = Some(grow);
                    tabs
                })
                .items_center()
                .gap(px(1.))
                .children(
                    visible
                        .iter()
                        .map(|source| self.source_tab(*source, theme, cx))
                        .collect::<Vec<_>>(),
                )
        });
        let connect = (!self.connectable().is_empty()).then(|| {
            div()
                .id("inbox-connect")
                .named(Role::Button, CONNECT_LABEL)
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .h(px(TAB))
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(RADIUS_DESKTOP.sm)
                .px(px(8.))
                .text_step(TEXT)
                .cursor_pointer()
                .tooltip(minicode_ui::tooltip::tooltip(CONNECT_LABEL))
                .map(|button| {
                    if open {
                        button.bg(theme.fill_selected).text_color(theme.text)
                    } else {
                        button
                            .text_color(theme.text_faint)
                            .hover(move |button| button.bg(hover).text_color(ink))
                    }
                })
                .reachable(minicode_outline(theme))
                .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_menu(Menu::Connect, cx)))
                .child(self.connect_anchor.probe())
                .child(Icon::new(
                    HugeIcon::Plus,
                    px(14.),
                    if open { theme.text } else { theme.text_faint },
                ))
                .child(div().min_w_0().truncate().child(ADD_CONNECTION))
        });
        div()
            .flex()
            .flex_none()
            .h(px(ROW))
            .items_center()
            .gap(px(1.))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .px(px(8.))
            .children(tabs)
            .children(connect)
    }

    fn render_tools(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filter_open = self.menu == Some(Menu::Filter);
        let unseen = self.source_has_unseen(cx);
        let marking = self.marking_all;
        let busy = self.busy();
        let mark_disabled = marking || !unseen;
        let search = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .items_center()
            .child(div().absolute().left(px(8.)).opacity(0.5).child(Icon::new(
                HugeIcon::Search,
                px(12.),
                theme.text,
            )))
            .child(
                div()
                    .w_full()
                    .pl(px(28.))
                    .pr(px(8.))
                    .text_step(TEXT)
                    .child(self.search.clone()),
            );
        let filter = tool(
            "inbox-filter",
            "Filter inbox",
            filter_open || self.filters_active(),
            false,
            theme,
        )
        .relative()
        .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_menu(Menu::Filter, cx)))
        .child(self.filter_anchor.probe())
        .child(Icon::new(
            HugeIcon::ListFilter,
            px(12.),
            theme.text_tertiary,
        ));
        let mark = tool(
            "inbox-mark-all",
            "Mark all as read",
            false,
            mark_disabled,
            theme,
        )
        .when(mark_disabled && !marking, |tool| tool.opacity(0.3))
        .when(!mark_disabled, |tool| {
            tool.reachable(minicode_outline(theme))
                .on_click(cx.listener(|inbox, _, _, cx| inbox.mark_all_read(cx)))
        })
        .child(if marking {
            spinner("inbox-marking", 14., theme.text_tertiary)
        } else {
            Icon::new(HugeIcon::CheckCheck, px(14.), theme.text_tertiary).into_any_element()
        });
        let refresh = tool("inbox-refresh", "Refresh", false, busy, theme)
            .when(!busy, |tool| {
                tool.reachable(minicode_outline(theme))
                    .on_click(cx.listener(|inbox, _, _, cx| inbox.refresh(cx)))
            })
            .child(if busy {
                spinner("inbox-refreshing", 14., theme.text_tertiary)
            } else {
                Icon::new(HugeIcon::RefreshCw, px(14.), theme.text_tertiary).into_any_element()
            });
        div()
            .flex()
            .flex_none()
            .h(px(ROW))
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .px(px(8.))
            .child(search)
            .child(filter)
            .child(mark)
            .child(refresh)
    }

    fn render_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let error = self.pages_error().map(|error| {
            div()
                .pb(px(8.))
                .text_step(TEXT)
                .text_color(theme.failed)
                .child(error)
        });
        let hover = theme.fill_subtle;
        let ink = theme.text;
        let body = if self.source_next().is_some() {
            let loading = self.loading_more;
            div()
                .id("inbox-load-more")
                .named(Role::Button, LOAD_MORE)
                .relative()
                .group(ROW_FILL_GROUP)
                .flex()
                .h(px(28.))
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(RADIUS_DESKTOP.sm)
                .text_step(TEXT)
                .text_color(theme.text_tertiary)
                .child(
                    row_fill()
                        .rounded(RADIUS_DESKTOP.sm)
                        .when(!loading, |fill| {
                            fill.group_hover(ROW_FILL_GROUP, move |fill| fill.bg(hover))
                        }),
                )
                .when(!loading, |button| {
                    button
                        .cursor_pointer()
                        .hover(move |button| button.text_color(ink))
                        .reachable(minicode_outline(theme))
                        .on_click(cx.listener(|inbox, _, _, cx| inbox.load_more(cx)))
                })
                .when(loading, |button| {
                    button.child(spinner("inbox-loading-more", 14., theme.text_tertiary))
                })
                .child(LOAD_MORE)
                .into_any_element()
        } else {
            div()
                .id("inbox-capped")
                .role(Role::Status)
                .text_step(TEXT)
                .text_color(theme.text_tertiary)
                .child(CAPPED)
                .into_any_element()
        };
        div()
            .px(px(12.))
            .pb(px(12.))
            .pt(px(4.))
            .children(error)
            .child(body)
            .into_any_element()
    }

    fn row(
        &mut self,
        index: usize,
        visible: &[InboxItem],
        selected: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::count("inbox rows rendered");
        let theme = *theme(cx);
        let Some(item) = visible.get(index) else {
            return self.render_footer(&theme, cx);
        };
        let key = item_key(item);
        let unseen = self.is_unseen(item, cx);
        let mark = self
            .projects
            .iter()
            .find(|project| {
                minicode_app_client::rules::paths::path_key(&project.path)
                    == minicode_app_client::rules::paths::path_key(&item.project_path)
            })
            .map(|project| project.mark.clone());
        let picked = item.clone();
        let now = jiff::Timestamp::now().as_millisecond();
        div()
            .px(px(6.))
            .pt(px(if index == 0 { 6. } else { 0. }))
            .pb(px(if index + 1 == visible.len() { 6. } else { 2. }))
            .child(card(
                CardState {
                    item,
                    active: selected == Some(key.as_str()),
                    related: self
                        .linked_sessions
                        .iter()
                        .filter(|session| matches_linked(item, &session.linked))
                        .count(),
                    unseen,
                    mark: mark.as_ref().filter(|_| !item.project_path.is_empty()),
                    now_ms: now,
                },
                &theme,
                cx.listener(move |inbox, _: &ClickEvent, _, cx| inbox.select(&picked, cx)),
                cx,
            ))
            .into_any_element()
    }

    fn render_list(
        &mut self,
        visible: &Rc<[InboxItem]>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sources = visible_sources(self.connections);
        if sources.is_empty() {
            return div()
                .px(px(12.))
                .py(px(12.))
                .text_step(TEXT)
                .text_color(theme.text_tertiary)
                .child(NO_SOURCES)
                .into_any_element();
        }
        if let Some(error) = self.source_error().filter(|_| visible.is_empty()) {
            return note(error.to_owned(), theme.text_tertiary).into_any_element();
        }
        if self.loading && self.items.is_empty() {
            return div()
                .flex()
                .justify_center()
                .py(px(40.))
                .child(spinner("inbox-loading", 16., theme.text_faint))
                .into_any_element();
        }
        let footer =
            !self.loading && (self.source_next().is_some() || self.source_capped().is_some());
        if visible.is_empty() {
            let text = empty_list_text(
                self.source,
                !self.search.read(cx).text().trim().is_empty(),
                self.filters_active(),
                self.filters.assigned_to_me,
                !self.has_projects(),
            );
            return div()
                .flex()
                .flex_col()
                .child(note(text, theme.text_tertiary))
                .when(footer, |body| body.child(self.render_footer(theme, cx)))
                .into_any_element();
        }
        self.sync_list(visible, footer);
        let selected = self.selected(visible).map(|item| item_key(&item));
        let rows = visible.clone();
        list(
            self.list.state().clone(),
            cx.processor(move |inbox, index, _, cx| {
                inbox.row(index, &rows, selected.as_deref(), cx)
            }),
        )
        .size_full()
        .into_any_element()
    }

    fn render_pane(
        &mut self,
        visible: &Rc<[InboxItem]>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let resizing = self.resizing.is_some();
        let alerts = self
            .list_error
            .iter()
            .chain(self.read_error.iter())
            .cloned()
            .chain(
                errors_by_source(&self.errors)
                    .into_iter()
                    .filter(|(source, _)| {
                        visible_sources(self.connections).contains(source)
                            && (*source != self.source || !visible.is_empty())
                    })
                    .map(|(source, error)| provider_error_text(source, &error)),
            )
            .map(|text| note(text, theme.failed).line_height(px(16.)))
            .collect::<Vec<_>>();
        let tools =
            (!visible_sources(self.connections).is_empty()).then(|| self.render_tools(theme, cx));
        let body = self.render_list(visible, theme, cx);
        let sash = div()
            .id("inbox-list-sash")
            .absolute()
            .top(px(HEADER))
            .bottom_0()
            .right(px(-1.))
            .w(px(SASH))
            .cursor(CursorStyle::ResizeLeftRight)
            .map(|sash| {
                if resizing {
                    sash.bg(theme.fill_strong)
                } else {
                    let hover = theme.fill_control;
                    sash.hover(move |sash| sash.bg(hover))
                }
            })
            .on_drag(ListSash, |sash, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| *sash)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|inbox, event: &MouseDownEvent, _, cx| {
                    inbox.resizing = Some((event.position.x, inbox.width));
                    cx.notify();
                }),
            )
            .on_click(cx.listener(|inbox, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    inbox.reset_width(cx);
                }
            }));
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .min_h_0()
            .w(px(self.width))
            .border_r_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .debug_selector(|| "inbox-sidebar-titlebar".to_owned())
                    .flex()
                    .flex_none()
                    .h(px(HEADER))
                    .items_center()
                    .border_b_1()
                    .border_color(theme.stroke_separator)
                    .titlebar_drag()
                    .child(
                        div()
                            .debug_selector(|| "page-title".to_owned())
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .ml(px(TITLE_X + self.title_inset))
                            .pr(px(TITLE_X))
                            .text_step(PX_13)
                            .child(Icon::new(HugeIcon::Inbox, px(14.), theme.text_tertiary))
                            .child(div().min_w_0().truncate().child("Inbox")),
                    ),
            )
            .child(self.render_sources(theme, cx))
            .children(tools)
            .children(alerts)
            .child(div().flex_1().min_h_0().child(body))
            .child(sash)
    }

    fn render_detail(
        &mut self,
        visible: &[InboxItem],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let empty = if visible_sources(self.connections).is_empty() {
            NO_SOURCES
        } else if !self.loading && self.items.is_empty() {
            NO_ITEMS
        } else {
            SELECT_ITEM
        };
        let selected = self.selected(visible);
        self.sync_detail(selected.as_ref(), window, cx);
        let shown = self.detail().cloned();
        let discussion = self.discussion().cloned();
        div()
            .debug_selector(|| "inbox-detail-pane".to_owned())
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .map(|pane| match shown {
                Some(detail) => pane
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(detail.cached(StyleRefinement::default().size_full())),
                    )
                    .children(discussion),
                None => pane
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px(px(24.))
                    .child(div().mb(px(12.)).child(Icon::new(
                        HugeIcon::Inbox,
                        px(24.),
                        theme.text_faint,
                    )))
                    .child(
                        div()
                            .text_step(PX_13)
                            .text_color(theme.text_tertiary)
                            .child(empty),
                    ),
            })
    }
}

impl Render for Inbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let visible: Rc<[InboxItem]> = self.visible(cx).into();
        let resizing = self.resizing.is_some();
        let pane = self.render_pane(&visible, &theme, cx);
        let detail = self.render_detail(&visible, &theme, window, cx);
        let menu = self.render_menu(&theme, window, cx);
        div()
            .id("inbox")
            .named(Role::Region, "Inbox")
            .track_focus(&self.focus)
            .relative()
            .children(minicode_ui::locator::surface(cx, "inbox", "Inbox"))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .text_color(theme.text)
            .on_key_down(cx.listener(|inbox, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    inbox.escape(cx);
                }
            }))
            .on_drag_move::<ListSash>(cx.listener(
                |inbox, event: &DragMoveEvent<ListSash>, window, cx| {
                    if let Some((start, width)) = inbox.resizing {
                        let next = width + f32::from(event.event.position.x - start);
                        inbox.resize(next, window, cx);
                    }
                },
            ))
            .when(resizing, |root| {
                root.child(
                    canvas(|_, _, _| {}, {
                        let entity = cx.entity().downgrade();
                        move |_, _, window, _| {
                            window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                                let _ = entity.update(cx, |inbox, cx| {
                                    if inbox.resizing.take().is_some() {
                                        inbox.commit_width(cx);
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    })
                    .absolute()
                    .size_0(),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(pane)
                    .child(detail),
            )
            .children(menu)
    }
}
