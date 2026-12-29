use super::*;
use minicode_app_core::diff_comment::ADD_HOVER;
use minicode_ui::focus::{Reachable, minicode_outline};

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct DiffFileHeader {
    id: SharedString,
    path: String,
    label: String,
    additions: u64,
    deletions: u64,
    expanded: bool,
    busy: bool,
    layout: FileLayout,
    pinned: bool,
    on_toggle: Option<Handler>,
    on_stage: Option<Handler>,
    on_discard: Option<Handler>,
}

impl DiffFileHeader {
    pub fn new(
        id: impl Into<SharedString>,
        path: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            label: label.into(),
            additions: 0,
            deletions: 0,
            expanded: true,
            busy: false,
            layout: FileLayout::Stacked,
            pinned: false,
            on_toggle: None,
            on_stage: None,
            on_discard: None,
        }
    }

    pub fn counts(mut self, additions: u64, deletions: u64) -> Self {
        self.additions = additions;
        self.deletions = deletions;
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn layout(mut self, layout: FileLayout) -> Self {
        self.layout = layout;
        self
    }

    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    pub fn on_stage(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_stage = Some(Rc::new(handler));
        self
    }

    pub fn on_discard(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_discard = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for DiffFileHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *theme(cx);
        let name = basename(&self.path).to_owned();
        let busy = self.busy;
        let tool_hover = theme.fill_control;
        let discard_group: SharedString = format!("diff-discard-{}", self.id).into();
        let discard = self.on_discard.map(|handler| {
            div()
                .id(SharedString::from(format!("diff-discard-{}", self.id)))
                .named(gpui::Role::Button, "Discard file")
                .group(discard_group.clone())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(TOOL_BUTTON))
                .rounded(RADIUS_DESKTOP.sm)
                .tooltip(tooltip("Discard file"))
                .when(busy, |button| button.opacity(DISABLED))
                .when(!busy, |button| {
                    button
                        .hover(move |style| style.bg(tool_hover))
                        .reachable(minicode_outline(&theme))
                        .on_click(move |_, window, cx| handler(window, cx))
                })
                .child(
                    Icon::new(HugeIcon::Undo2, px(TOOL_ICON), theme.text_tertiary)
                        .stroke(STROKE)
                        .when(!busy, |icon| {
                            icon.group_hover_color(discard_group.clone(), theme.text)
                        }),
                )
        });
        let stage = self.on_stage.map(|handler| {
            div()
                .id(SharedString::from(format!("diff-stage-{}", self.id)))
                .named(gpui::Role::Button, "Stage file")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(STAGE_BUTTON))
                .rounded(RADIUS_DESKTOP.xs)
                .bg(theme.accent)
                .tooltip(tooltip("Stage file"))
                .when(busy, |button| button.opacity(DISABLED))
                .when(!busy, |button| {
                    button
                        .hover(|style| style.opacity(ADD_HOVER))
                        .reachable(minicode_outline(&theme))
                        .on_click(move |_, window, cx| handler(window, cx))
                })
                .child(
                    Icon::new(HugeIcon::Check, px(STAGE_ICON), theme.on_accent)
                        .stroke(STAGE_STROKE),
                )
        });
        let toggle = self.on_toggle;
        let bordered = self.layout == FileLayout::Stacked || self.expanded;
        div()
            .flex()
            .w_full()
            .items_center()
            .gap(px(GAP))
            .px(px(HEADER_PAD_X))
            .py(px(HEADER_PAD_Y))
            .when(!self.pinned, |header| header.bg(theme.fill_subtle))
            .when(bordered, |header| {
                header.border_b_1().border_color(theme.stroke_separator)
            })
            .child(
                div()
                    .id(SharedString::from(format!("diff-toggle-{}", self.id)))
                    .named(gpui::Role::Button, self.label.clone())
                    .aria_expanded(self.expanded)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(GAP))
                    .when_some(toggle, |button, handler| {
                        button
                            .cursor_pointer()
                            .reachable(minicode_outline(&theme))
                            .on_click(move |_, window, cx| handler(window, cx))
                    })
                    .child(
                        Icon::new(
                            if self.expanded {
                                HugeIcon::ChevronDown
                            } else {
                                HugeIcon::ChevronRight
                            },
                            px(CHEVRON),
                            theme.text_tertiary,
                        )
                        .stroke(STROKE),
                    )
                    .child(file_type_icon(&name, px(TYPE_ICON)))
                    .child(
                        div()
                            .id(SharedString::from(format!("diff-label-{}", self.id)))
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family(mono_family(cx))
                            .text_step(LABEL_TEXT)
                            .text_color(theme.text_secondary)
                            .tooltip(tooltip(self.label.clone()))
                            .child(self.label),
                    )
                    .children(diff_counts(self.additions, self.deletions, &theme)),
            )
            .children(discard)
            .children(stage)
    }
}
