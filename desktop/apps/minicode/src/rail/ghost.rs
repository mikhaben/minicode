use super::*;
use std::cell::Cell;
use std::rc::Rc;

use gpui::{Pixels, Render, Styled};
use minicode_theme::SHADOW_FLOAT;

#[derive(Clone, Debug)]
pub enum GhostLook {
    Session {
        card: Box<Card>,
        width: Pixels,
    },
    Header {
        kind: SectionKind,
        title: String,
        expanded: bool,
        width: Pixels,
    },
}

pub struct Ghost {
    pub look: Option<GhostLook>,
    pub lift_x: Pixels,
    pub clamp: Rc<Cell<f32>>,
}

impl Ghost {
    pub fn none() -> Self {
        Ghost {
            look: None,
            lift_x: px(0.),
            clamp: Rc::default(),
        }
    }
}

impl Render for Ghost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let Some(look) = &self.look else {
            return div().into_any_element();
        };
        let lifted = div()
            .relative()
            .left(self.lift_x - window.mouse_position().x)
            .top(px(self.clamp.get()))
            .rounded(RADIUS_DESKTOP.sm)
            .bg(theme.bg.blend(theme.fill_selected))
            .border_1()
            .border_color(theme.stroke_strong)
            .shadow(vec![SHADOW_FLOAT])
            .child(minicode_ui::reorder::grabbing_cursor());
        let riding = match look {
            GhostLook::Session { card, width } => {
                let title = div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_step(TITLE_TEXT)
                    .line_height(relative(TITLE_LEADING))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(SharedString::from(card.title.clone()));
                let pin = card
                    .pinned
                    .then(|| Icon::new(HugeIcon::Pin, px(META_ICON), theme.text_tertiary));
                let age = indicator(
                    format!("{}-ghost-spinner", card.id),
                    card,
                    false,
                    minicode_ui::orb_family(cx),
                    &theme,
                );
                lifted
                    .debug_selector(|| "lifted-session".to_owned())
                    .w(*width)
                    .flex()
                    .items_center()
                    .gap_x(px(CARD_GAP))
                    .px(px(CARD_PAD_X))
                    .py(px(CARD_PAD_Y))
                    .children(pin)
                    .child(title)
                    .child(age)
                    .into_any_element()
            }
            GhostLook::Header {
                kind,
                title,
                expanded,
                width,
            } => {
                let is_project = matches!(kind, SectionKind::Project { .. });
                let (resting, _) = header_glyph(kind, *expanded, &theme);
                lifted
                    .debug_selector(|| "lifted-header".to_owned())
                    .w(*width)
                    .flex()
                    .items_center()
                    .gap(px(HEADER_GAP))
                    .h(px(HEADER_HEIGHT))
                    .px(px(if is_project { 10. } else { HEADER_PAD_X }))
                    .children((!is_project).then_some(resting))
                    .children(header_mark(kind, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_step(TITLE_TEXT)
                            .line_height(relative(TITLE_LEADING))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_project {
                                theme.text_tertiary
                            } else {
                                theme.text
                            })
                            .child(SharedString::from(title.clone())),
                    )
                    .into_any_element()
            }
        };
        div().child(riding).into_any_element()
    }
}

pub fn gliding(row: AnyElement, piece: Piece, theme: &Theme) -> AnyElement {
    let side = px(LIST_PAD_X + f32::from(piece.inset_x));
    div()
        .relative()
        .child(
            div()
                .absolute()
                .top_0()
                .bottom(px(f32::from(piece.margin_bottom)))
                .left(side)
                .right(side)
                .rounded(RADIUS_DESKTOP.sm)
                .bg(theme.bg.blend(theme.fill_selected))
                .shadow(vec![SHADOW_FLOAT]),
        )
        .child(row)
        .into_any_element()
}
