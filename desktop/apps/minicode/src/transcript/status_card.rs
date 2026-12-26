use super::*;
use minicode_ui::type_scale::TypeScaled;

const PAD_X: f32 = 16.;
const FOLDED_PAD_Y: f32 = 10.;
const OPEN_PAD_TOP: f32 = 14.;
const OPEN_PAD_BOTTOM: f32 = 16.;
const OPEN_BODY_TOP: f32 = 8.;
const GAP: f32 = 12.;
const TITLE_GAP: f32 = 10.;
const TITLE_TEXT: TextStep = PX_14;
const TITLE_LINE: f32 = 20.;
const LINE_TEXT: TextStep = PX_13;
const LINE_LINE: f32 = 19.;
const LINE_GAP: f32 = 7.;
const CHEVRON: f32 = 14.;
const HOVER_ALPHA: f32 = 0.05;
pub(super) const BORDER_ALPHA: f32 = 0.22;
pub(super) const FILL_ALPHA: f32 = 0.07;
pub(super) const CARD_ICON: f32 = 16.;
pub(super) const LINE_ICON: f32 = 13.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CardTone {
    Needs,
    Failed,
    Past,
}

impl CardTone {
    pub(super) fn ink(self, theme: &Theme) -> gpui::Hsla {
        match self {
            CardTone::Needs => theme.needs,
            CardTone::Failed => theme.failed,
            CardTone::Past => theme.text_tertiary,
        }
    }

    fn frame(self, theme: &Theme) -> (gpui::Hsla, gpui::Hsla, gpui::Hsla) {
        match self {
            CardTone::Needs | CardTone::Failed => {
                let ink = self.ink(theme);
                (
                    ink.opacity(BORDER_ALPHA),
                    ink.opacity(FILL_ALPHA),
                    ink.opacity(HOVER_ALPHA),
                )
            }
            CardTone::Past => (theme.stroke_control, theme.fill_subtle, theme.fill_hover),
        }
    }

    fn title(self, theme: &Theme) -> gpui::Hsla {
        match self {
            CardTone::Needs | CardTone::Failed => theme.text,
            CardTone::Past => theme.text_secondary,
        }
    }

    pub(super) fn line(self, theme: &Theme) -> gpui::Hsla {
        match self {
            CardTone::Needs | CardTone::Failed => theme.text_secondary,
            CardTone::Past => theme.text_tertiary,
        }
    }
}

pub(super) struct StatusCard {
    pub selector: String,
    pub toggle: String,
    pub name: SharedString,
    pub tone: CardTone,
    pub mark: AnyElement,
    pub title: AnyElement,
    pub summary: Option<AnyElement>,
    pub body: Option<AnyElement>,
    pub open: bool,
}

pub(super) fn card_line(mark: Option<AnyElement>, text: String) -> AnyElement {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(LINE_GAP))
        .children(mark.map(|mark| div().flex_none().child(mark)))
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
}

pub(super) fn card_body(
    selector: &str,
    line: Option<AnyElement>,
    raw: Option<(String, SharedString)>,
    actions: Option<AnyElement>,
) -> Option<AnyElement> {
    if line.is_none() && raw.is_none() && actions.is_none() {
        return None;
    }
    let (detail, acts) = (format!("{selector}-detail"), format!("{selector}-actions"));
    let detail_lines = (line.is_some() || raw.is_some()).then(|| {
        div()
            .debug_selector(move || detail.clone())
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(LINE_GAP))
            .children(line)
            .children(raw.map(|(text, mono)| {
                div()
                    .min_w_0()
                    .font_family(mono)
                    .text_step(PX_12)
                    .child(SharedString::from(text))
            }))
    });
    Some(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(GAP))
            .children(detail_lines)
            .children(actions.map(|actions| {
                div()
                    .debug_selector(move || acts.clone())
                    .flex()
                    .child(actions)
            }))
            .into_any_element(),
    )
}

impl StatusCard {
    pub(super) fn draw(
        self,
        theme: &Theme,
        toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> gpui::Div {
        self.draw_with_action(theme, None, toggle)
    }

    pub(super) fn draw_with_action(
        self,
        theme: &Theme,
        action: Option<AnyElement>,
        toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> gpui::Div {
        let StatusCard {
            selector,
            toggle: toggle_selector,
            name,
            tone,
            mark,
            title,
            summary,
            body,
            open,
        } = self;
        let (border, fill, hover) = tone.frame(theme);
        let folds = body.is_some();
        let open = open && folds;
        let head = div()
            .id(SharedString::from(toggle_selector.clone()))
            .debug_selector(move || toggle_selector.clone())
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(TITLE_GAP))
            .px(px(PAD_X))
            .when(open, |head| {
                head.pt(px(OPEN_PAD_TOP))
                    .pb(px(GAP))
                    .rounded_t(RADIUS_DESKTOP.lg)
            })
            .when(!open, |head| {
                head.py(px(FOLDED_PAD_Y)).rounded(RADIUS_DESKTOP.lg)
            })
            .when(folds, |head| {
                head.named(Role::Button, name)
                    .aria_expanded(open)
                    .cursor_pointer()
                    .reachable(minicode_outline(theme))
                    .hover(move |head| head.bg(hover))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        toggle(!open, window, cx);
                    })
            })
            .child(div().flex_none().child(mark))
            .child(
                div()
                    .min_w_0()
                    .text_step(TITLE_TEXT)
                    .line_height(px(TITLE_LINE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tone.title(theme))
                    .when(!open && folds, |title| title.truncate())
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .justify_end()
                    .text_step(LINE_TEXT)
                    .line_height(px(LINE_LINE))
                    .text_color(tone.line(theme))
                    .children(summary.filter(|_| !open)),
            )
            .children(folds.then(|| {
                div().flex_none().child(Icon::new(
                    if open {
                        HugeIcon::ChevronUp
                    } else {
                        HugeIcon::ChevronDown
                    },
                    px(CHEVRON),
                    theme.text_faint,
                ))
            }));
        let head = match action {
            Some(action) => div()
                .flex()
                .min_w_0()
                .items_center()
                .pr(px(PAD_X))
                .child(head.flex_1())
                .child(action)
                .into_any_element(),
            None => head.into_any_element(),
        };
        div()
            .w_full()
            .min_w_0()
            .px(px(NOTICE_PAD_X))
            .py(px(NOTICE_PAD_Y))
            .child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .rounded(RADIUS_DESKTOP.lg)
                    .border_1()
                    .border_color(border)
                    .bg(fill)
                    .child(head)
                    .children(body.filter(|_| open).map(|body| {
                        div()
                            .min_w_0()
                            .px(px(PAD_X))
                            .pt(px(OPEN_BODY_TOP))
                            .pb(px(OPEN_PAD_BOTTOM))
                            .text_step(LINE_TEXT)
                            .line_height(px(LINE_LINE))
                            .text_color(tone.line(theme))
                            .child(body)
                    })),
            )
    }
}
