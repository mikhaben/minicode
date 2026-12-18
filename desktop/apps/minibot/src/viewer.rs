use gpui::px;
use minicode_theme::MiniTokens;
use minicode_ui::modal::Motion;
use minicode_ui::viewer::ViewerLook;

const CANVAS_SHARE: f32 = 0.94;

pub fn look(t: &MiniTokens) -> ViewerLook {
    let mut canvas = t.canvas;
    canvas.a *= CANVAS_SHARE;
    ViewerLook {
        canvas,
        checker: [t.ink, t.canvas.opacity(0.14)],
        scrim: t.dialog_backdrop,
        ease: t.ease,
        motion: Motion::Fade,
        blur: None,
        label_prefix: "".into(),
        radius: t.r_sm,
        shadow: t.shadow_lg.clone(),
        close_fill: t.sunk,
        close_hover: t.sunk2,
        close_ink: t.ink,
        close_hover_ink: t.ink,
        close_border: None,
        close_shadow: Vec::new(),
        close_blur: None,
        close_ring: None,
        close_label: "Close".into(),
        close_tooltip: None,
        previous_tooltip: None,
        next_tooltip: None,
        padding: px(48.),
        close: px(40.),
        close_inset: px(16.),
        close_icon: px(18.),
        video_fill: t.sunk,
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div};
    use minicode_app_client::rules::blobs::Blob;
    use minicode_theme::MiniMode;
    use minicode_ui::modal::RISE;
    use minicode_ui::photos::decoded_image;
    use minicode_ui::viewer::{Gallery, ViewerItem, Viewing, viewer};

    use super::look;

    const WIDE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="840" height="300"><rect width="840" height="300" fill="red"/></svg>"#;

    struct Host {
        viewing: Viewing,
        focus: minicode_ui::modal::ModalFocus,
        closed: std::rc::Rc<std::cell::Cell<usize>>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let look = look(minicode_ui::minibot_tokens(cx));
            div()
                .size_full()
                .child(viewer(&look, window, cx, &self.viewing, &self.focus, {
                    let closed = self.closed.clone();
                    move |_, _| closed.set(closed.get() + 1)
                }))
        }
    }

    #[gpui::test]
    fn minibots_viewer_settles_down_into_place_and_its_close_button_has_no_line(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| crate::app::apply_theme(MiniMode::Night, cx));
        let blob = Blob {
            name: "wide.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: WIDE.len() as u64,
            bytes: WIDE.as_bytes().to_vec(),
        };
        let image = decoded_image(blob, cx.update(|cx| cx.svg_renderer())).expect("decodes");
        let closed = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = closed.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let focus = minicode_ui::modal::ModalFocus::new(cx);
            focus.focus(window, cx);
            Host {
                viewing: Viewing::new(
                    Gallery::new([ViewerItem::image(image, "wide.svg".into())].into(), 0)
                        .expect("one photo"),
                    cx.background_executor().now(),
                ),
                focus,
                closed: counted,
            }
        });
        cx.run_until_parked();
        let photo = cx.debug_bounds("viewer-image").expect("the photo");
        let viewport = cx.update(|window, _| window.viewport_size());
        let rest = (viewport.height - photo.size.height) / 2.;
        assert!(
            rest - photo.origin.y > gpui::px(RISE / 2.),
            "the photo starts at {:?}, its rest is {rest:?}",
            photo.origin.y
        );
        assert!(cx.update(|window, cx| window.simulate_next_frame(cx)) > 0);
        let close = cx.debug_bounds("viewer-close").expect("the close button");
        let scaled = close.scale(cx.update(|window, _| window.scale_factor()));
        let lined = cx.update(|window, _| {
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.bounds == scaled && quad.border_widths.top.0 > 0.)
        });
        assert!(!lined, "MiniBot's close button gained a line");
        let frosted = cx.update(|window, _| {
            window
                .painted_quads()
                .iter()
                .any(|quad| gpui::backdrop_filter(quad).is_some())
        });
        assert!(!frosted, "MiniBot's viewer gained a blur");
        cx.simulate_keystrokes("shift");
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").expect("enter parses"),
        });
        cx.run_until_parked();
        assert_eq!(
            closed.get(),
            0,
            "Enter closed MiniBot's viewer through its close button"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(closed.get(), 1, "Escape no longer reaches MiniBot's viewer");
    }
}
