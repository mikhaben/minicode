use super::*;

#[cfg(test)]
#[path = "side_panel_layout_tests.rs"]
mod layout_tests;

impl Workspace {
    pub(super) fn sync_sidebar_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_rail = self.sessions_in_rail(cx);
        let left_rail = self.sidebar_in_rail && !in_rail;
        self.sidebar_in_rail = in_rail;
        if left_rail {
            self.sidebar = Sidebar::Sessions;
        } else if in_rail && self.sidebar == Sidebar::Sessions {
            self.sidebar = Sidebar::Explorer;
            self.ensure_tree(window, cx);
        }
    }

    pub(super) fn show_panel(
        &mut self,
        sidebar: Sidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.column_open(cx) {
            self.toggle_session_sidebar(cx);
        }
        self.show_sidebar(sidebar, window, cx);
    }

    pub(super) fn load_failure_lines(&self, theme: &minicode_theme::Theme) -> Vec<AnyElement> {
        self.load_failures
            .lines(self.sessions.projects())
            .into_iter()
            .enumerate()
            .map(|(index, line)| {
                div()
                    .debug_selector(move || format!("rail-load-failure-{index}"))
                    .px(px(12.))
                    .py(px(4.))
                    .text_step(STATUS_TEXT)
                    .text_color(theme.text_tertiary)
                    .child(SharedString::from(line))
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn listed_bucket(&self, cx: &gpui::App) -> NavigatorBucket {
        if self.sessions_in_rail(cx) || !self.layout.rail_open {
            NavigatorBucket::All
        } else {
            self.bucket
        }
    }

    pub(super) fn shown_sidebar(&self, cx: &gpui::App) -> Sidebar {
        match self.sidebar {
            Sidebar::Sessions if self.sessions_in_rail(cx) => Sidebar::Explorer,
            sidebar => sidebar,
        }
    }

    pub(super) fn session_rows(
        &mut self,
        theme: &minicode_theme::Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.chrome_in_rail_list(cx);
        let empty = (self.sessions.is_loaded() && self.rail_items.is_empty()).then(|| {
            match self.narrow.empty_message().or(self.empty_message(cx)) {
                Some(message) => rail::narrowed_empty(message, theme).into_any_element(),
                None => rail::empty_sessions(theme).into_any_element(),
            }
        });
        if chrome && self.rail_items.is_empty() {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(self.rail_chrome(theme, window, cx))
                .children(empty)
                .into_any_element();
        }
        if let Some(empty) = empty {
            return empty;
        }
        if self.dragging.is_lifting() && !cx.has_active_drag() {
            self.cancel_lift(cx);
        }
        self.parts.rail_list()
    }

    pub(super) fn rail_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.chrome_in_rail_list(cx);
        let lifting = self.dragging.is_lifting();
        let sticky = self.sticky_rail_header(window, cx);
        let clip_top = sticky.as_ref().map_or(px(0.), |(bottom, _)| *bottom);
        let rows = div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                self.rail_motion.list(
                    list(
                        self.rail.state().clone(),
                        cx.processor(|workspace, index, window, cx| {
                            let row = workspace.render_rail_item(index, window, cx);
                            if index > 0 || !workspace.chrome_in_rail_list(cx) {
                                return row;
                            }
                            let theme = *minicode_ui::theme(cx);
                            div()
                                .flex()
                                .flex_col()
                                .w_full()
                                .child(workspace.rail_chrome(&theme, window, cx))
                                .child(row)
                                .into_any_element()
                        }),
                    )
                    .pt(rail::list_pad_top(chrome))
                    .pb(px(rail::LIST_PAD_X))
                    .flex_1()
                    .min_w_0()
                    .h_full(),
                ),
            )
            .into_any_element();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .debug_selector(|| "rail-session-list".to_owned())
            .relative()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(|workspace, _, _, cx| workspace.press_list(cx)))
            .on_drag_move(cx.listener(|workspace, event, _, cx| workspace.lift_moved(event, cx)))
            .on_modifiers_changed(cx.listener(
                |workspace, event: &gpui::ModifiersChangedEvent, _, cx| {
                    workspace.lift_modifiers(event.modifiers, cx)
                },
            ))
            .children(lifting.then(|| drag::release(cx)))
            .on_scroll_wheel(
                cx.listener(|workspace, event: &gpui::ScrollWheelEvent, _, cx| {
                    if !touch_without_scroll(event) && workspace.close_list_menus() {
                        cx.notify();
                    }
                }),
            )
            .child(ClipTop {
                top: clip_top,
                child: rows,
            })
            .children(sticky.map(|(_, element)| minicode_ui::orb::occluding(element)))
            .child(self.rail.scrollbar())
            .into_any_element()
    }

    pub(super) fn panel_rows(
        &mut self,
        sidebar: Sidebar,
        theme: &minicode_theme::Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if sidebar == Sidebar::Sessions {
            return self.session_rows(theme, window, cx);
        }
        let in_project = self.tree_root(cx).is_some_and(|root| {
            minicode_display::paths::looks_like_project(&crate::scope::host_path(&root).1)
        });
        if !in_project {
            return rail::no_project_folder(theme).into_any_element();
        }
        let view: Option<AnyView> = match sidebar {
            Sidebar::Explorer => self.tree.as_ref().map(|tree| tree.view.clone().into()),
            Sidebar::Changes => self
                .changes
                .as_ref()
                .map(|changes| changes.view.clone().into()),
            Sidebar::History => self
                .changes
                .as_ref()
                .map(|changes| changes.graph.clone().into()),
            Sidebar::Sessions => None,
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .children(view.map(|view| view.cached(super::panes::pane().min_h_0())))
            .into_any_element()
    }
}

struct ClipTop {
    top: gpui::Pixels,
    child: AnyElement,
}

impl gpui::IntoElement for ClipTop {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for ClipTop {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, ()) {
        let child = self.child.request_layout(window, cx);
        let mut style = gpui::Style {
            display: gpui::Display::Flex,
            flex_direction: gpui::FlexDirection::Column,
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.)),
            ..gpui::Style::default()
        };
        style.min_size.height = px(0.).into();
        (window.request_layout(style, [child], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        if self.top <= px(0.) {
            self.child.paint(window, cx);
            return;
        }
        let clipped = gpui::Bounds::from_corners(
            gpui::point(
                bounds.left(),
                (bounds.top() + self.top).min(bounds.bottom()),
            ),
            bounds.bottom_right(),
        );
        let mask = window.content_mask().bounds.intersect(&clipped);
        window.with_content_mask(Some(gpui::ContentMask { bounds: mask }), |window| {
            self.child.paint(window, cx)
        });
    }
}
