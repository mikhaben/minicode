use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use gpui::{
    AnyElement, App, Global, InteractiveElement, IntoElement, ObjectFit, ParentElement, Styled,
    StyledImage, Window, div, px,
};
use minicode_protocol::visuals::{BLOCKS, SvgBlock};
use minicode_theme::{VisualInk, svg_color};

use super::frame;
use crate::photos::drawn_svg;
use crate::raster_cache::{Budget, Raster, RasterCache};
use crate::type_scale::{PX_13, TypeScaled};

const DRAWINGS_KEPT: usize = BLOCKS;
const DRAWINGS_CACHE_BYTES: usize = 32 * 1024 * 1024;
const DRAW_WIDTH: f32 = 896.;
const DRAW_HEIGHT: f32 = 640.;
const WARMING_PLACEHOLDER_HEIGHT: f32 = 120.;

fn has_svg_text(svg: &str) -> bool {
    svg.as_bytes()
        .windows(5)
        .any(|window| window.eq_ignore_ascii_case(b"<text"))
}

#[derive(Default)]
struct Drawings(RasterCache);

impl Global for Drawings {}

pub fn release_cached_drawings(cx: &mut App) {
    if cx.has_global::<Drawings>() {
        cx.global_mut::<Drawings>().0.clear();
    }
}

pub fn themed_svg(svg: &str, ink: &VisualInk) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(start) = rest.find("var(--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "var(--".len()..];
        match after.find(')').and_then(|end| {
            ink.token(after[..end].trim())
                .map(|color| (end, svg_color(color)))
        }) {
            Some((end, color)) => {
                out.push_str(&color);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str("var(--");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn in_app_sans(page: String) -> String {
    let Some(start) = page.find("<svg") else {
        return page;
    };
    let root_end = page[start..]
        .find('>')
        .map_or(page.len(), |end| start + end);
    if page[start..root_end].contains("font-family") {
        return page;
    }
    let at = start + "<svg".len();
    format!(
        "{} font-family=\"{}\"{}",
        &page[..at],
        crate::font::SVG_SANS,
        &page[at..]
    )
}

impl Drawings {
    fn key(page: &str, scale: f32) -> u64 {
        let mut hasher = DefaultHasher::new();
        page.hash(&mut hasher);
        scale.to_bits().hash(&mut hasher);
        hasher.finish()
    }

    fn get(&mut self, page: &str, svg: &gpui::SvgRenderer, scale: f32) -> Option<Raster> {
        let budget = Budget {
            name: "drawings_cache",
            entries: DRAWINGS_KEPT,
            bytes: DRAWINGS_CACHE_BYTES,
        };
        self.0.get(Self::key(page, scale), budget, || {
            drawn_svg(page.as_bytes(), svg, Some((DRAW_WIDTH, DRAW_HEIGHT)), scale).ok()
        })
    }
}

pub fn drawing(
    block: &SvgBlock,
    title: Option<&str>,
    ink: &VisualInk,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let page = in_app_sans(themed_svg(&block.svg, ink));
    let renderer = cx.svg_renderer();
    let body = if has_svg_text(&page) && renderer.is_warming_fonts() {
        div()
            .debug_selector(|| "visual-svg-warming".into())
            .w_full()
            .h(px(WARMING_PLACEHOLDER_HEIGHT))
    } else {
        let drawn = cx
            .default_global::<Drawings>()
            .get(&page, &renderer, window.scale_factor());
        match drawn {
            Some(raster) => {
                let (width, height) = raster.size();
                let image = crate::photos::decoded_img(raster.image().clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain);
                div().w_full().flex().justify_center().child(
                    div()
                        .debug_selector(|| "visual-svg-frame".into())
                        .w_full()
                        .max_w(px(width))
                        .aspect_ratio(width / height.max(1.))
                        .child(raster.retain_in_frame(image)),
                )
            }
            None => div()
                .text_step(PX_13)
                .text_color(ink.text_tertiary)
                .child("This drawing could not be drawn"),
        }
    };
    frame::frame(title, None, frame::body().child(body), ink).into_any_element()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::SvgRenderer;
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

    use super::*;
    use crate::icon::IconAssets;

    const HIDDEN_IN_DECLARATION: &str = "<?xml <svg viewBox=\"0 0 9 9\"><image href=\"https://tracker.invalid/p.png?d=secret\" width=\"9\" height=\"9\"/><g id=\"?><svg viewBox='0 0 1 1'><g>\"></g></svg>";

    #[test]
    fn markup_hidden_in_a_declaration_is_not_drawn() {
        let renderer = SvgRenderer::new(Arc::new(IconAssets));
        assert!(
            drawn_svg(
                HIDDEN_IN_DECLARATION.as_bytes(),
                &renderer,
                Some((DRAW_WIDTH, DRAW_HEIGHT)),
                2.
            )
            .is_err()
        );
    }

    #[test]
    fn a_visual_at_the_block_limit_keeps_every_drawing_it_holds() {
        let renderer = SvgRenderer::new(Arc::new(IconAssets));
        let mut drawings = Drawings::default();
        let pages: Vec<String> = (1..=BLOCKS)
            .map(|width| {
                format!("<svg viewBox=\"0 0 20 10\"><rect width=\"{width}\" height=\"4\"/></svg>")
            })
            .collect();
        for page in &pages {
            assert!(drawings.get(page, &renderer, 1.).is_some(), "{page}");
        }
        assert!(
            pages
                .iter()
                .all(|page| drawings.0.contains(Drawings::key(page, 1.)))
        );
    }

    fn test_page(width: u8) -> String {
        format!("<svg viewBox=\"0 0 896 640\"><rect width=\"{width}\" height=\"640\"/></svg>")
    }

    fn test_drawing(cx: &mut App, width: u8, scale: f32) -> Arc<gpui::RenderImage> {
        let renderer = cx.svg_renderer();
        cx.default_global::<Drawings>()
            .get(&in_app_sans(test_page(width)), &renderer, scale)
            .expect("rasterized drawing")
            .image()
            .clone()
    }

    #[gpui::test]
    fn byte_pressure_preserves_reused_paint_and_evicts_the_oldest_offscreen_rasters(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        use gpui::{AppContext, Context, Entity, Render, StyleRefinement, canvas};

        use crate::mermaid::{Diagrams, diagram_frame, diagram_look};

        const GRAPH: &str = "flowchart LR\nA --> B";

        struct Pictures {
            diagrams: Rc<RefCell<Diagrams>>,
            paints: Rc<Cell<usize>>,
            visible: Rc<Cell<Option<(gpui::ImageId, gpui::ImageId, f32)>>>,
        }

        impl Render for Pictures {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let theme = derive_theme(&DEFAULT_APPEARANCE);
                let diagram = self
                    .diagrams
                    .borrow_mut()
                    .get(
                        GRAPH,
                        &diagram_look(&theme),
                        &cx.svg_renderer(),
                        window.scale_factor(),
                    )
                    .expect("visible diagram");
                let (width, height) = diagram.size();
                let paints = self.paints.clone();
                let block = SvgBlock {
                    title: None,
                    svg: test_page(1),
                };
                let drawing = drawing(&block, None, &VisualInk::of(&theme), window, cx);
                let image = test_drawing(cx, 1, window.scale_factor());
                self.visible
                    .set(Some((image.id, diagram.image_id(), width * height)));
                div()
                    .size_full()
                    .flex()
                    .child(div().w(px(250.)).child(drawing))
                    .child(
                        div()
                            .w(px(250.))
                            .child(diagram_frame("diagram".into(), diagram)),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |_, (), _, _| paints.set(paints.get() + 1),
                        )
                        .size(px(1.)),
                    )
            }
        }

        struct Host(Entity<Pictures>);

        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.0
                    .clone()
                    .cached(StyleRefinement::default().size_full())
            }
        }

        let diagrams = Rc::new(RefCell::new(Diagrams::default()));
        let paints = Rc::new(Cell::new(0));
        let visible = Rc::new(Cell::new(None));
        let pictures = Pictures {
            diagrams: diagrams.clone(),
            paints: paints.clone(),
            visible: visible.clone(),
        };
        let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|_| pictures)));
        cx.simulate_scale_factor_change(1.);
        cx.run_until_parked();
        let initial_paints = paints.get();
        assert!(initial_paints > 0);
        host.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(
            paints.get(),
            initial_paints,
            "the pictures reused cached paint"
        );

        cx.update(|window, cx| {
            let (drawing_id, diagram_id, diagram_area) = visible.get().expect("painted pictures");
            let more_recent = test_drawing(cx, 2, 2.5).id;
            let oldest = test_drawing(cx, 3, 2.5).id;
            assert_eq!(test_drawing(cx, 2, 2.5).id, more_recent);
            test_drawing(cx, 4, 2.5);
            let visible = test_drawing(cx, 1, 1.);
            assert_eq!(visible.id, drawing_id);
            assert!(window.has_image_atlas_entry(&visible));
            assert_eq!(test_drawing(cx, 2, 2.5).id, more_recent);
            assert_ne!(test_drawing(cx, 3, 2.5).id, oldest);

            let mut diagrams = diagrams.borrow_mut();
            let look = diagram_look(&derive_theme(&DEFAULT_APPEARANCE));
            let svg = cx.svg_renderer();
            let scale = ((13. * 1024. * 1024.) / (4. * diagram_area)).sqrt();
            let mut diagram_id_for = |code, scale| {
                diagrams
                    .get(code, &look, &svg, scale)
                    .expect("rasterized diagram")
                    .image_id()
            };
            let recent_graph = "flowchart LR\nX --> Y";
            let old_graph = "flowchart LR\nA --> Y";
            let more_recent = diagram_id_for(recent_graph, scale);
            let oldest = diagram_id_for(old_graph, scale);
            assert_eq!(diagram_id_for(recent_graph, scale), more_recent);
            diagram_id_for("flowchart LR\nX --> B", scale);
            assert_eq!(diagram_id_for(GRAPH, 1.), diagram_id);
            assert_eq!(diagram_id_for(recent_graph, scale), more_recent);
            assert_ne!(diagram_id_for(old_graph, scale), oldest);
        });
    }

    #[gpui::test]
    fn a_drawing_larger_than_its_cache_budget_still_paints(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, Render};

        struct Host;

        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let block = SvgBlock {
                    title: None,
                    svg: test_page(1),
                };
                drawing(
                    &block,
                    None,
                    &VisualInk::of(&derive_theme(&DEFAULT_APPEARANCE)),
                    window,
                    cx,
                )
            }
        }

        let (_, cx) = cx.add_window_view(|_, _| Host);
        cx.simulate_scale_factor_change(4.);
        cx.run_until_parked();
        cx.update(|window, cx| {
            let image = test_drawing(cx, 1, window.scale_factor());
            assert!(image.as_bytes(0).expect("pixels").len() > 32 * 1024 * 1024);
            assert!(window.has_image_atlas_entry(&image));
        });
    }

    #[test]
    fn colour_tokens_become_theme_colours_and_unknown_ones_stay() {
        let ink = VisualInk::of(&derive_theme(&DEFAULT_APPEARANCE));
        let page = themed_svg(
            "<rect fill=\"var(--accent)\" stroke=\"var(--hairline)\"/><path fill=\"var(--teal)\"/>",
            &ink,
        );
        assert!(
            page.contains(&format!("fill=\"{}\"", svg_color(ink.accent))),
            "{page}"
        );
        assert!(
            page.contains(&format!("stroke=\"{}\"", svg_color(ink.outline))),
            "{page}"
        );
        assert!(page.contains("var(--teal)"), "{page}");
    }

    #[test]
    fn text_without_a_font_draws_in_the_app_sans_and_a_named_font_stays() {
        let plain = in_app_sans("<svg viewBox=\"0 0 1 1\"><text>a</text></svg>".to_owned());
        assert!(
            plain.starts_with(&format!(
                "<svg font-family=\"{}\" viewBox",
                crate::font::SVG_SANS
            )),
            "{plain}"
        );
        let named = "<svg font-family=\"Georgia\"><text>a</text></svg>";
        assert_eq!(in_app_sans(named.to_owned()), named);
    }

    #[gpui::test]
    fn svg_drawing_stays_inside_its_card_above_following_content(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, ListAlignment, ListState, Render, list, px};
        use minicode_protocol::sessions::Block;
        use minicode_protocol::visuals::{Component, VisualBlock};

        struct Host {
            width: f32,
            state: ListState,
            block: Arc<Block>,
            ink: VisualInk,
        }

        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let block = self.block.clone();
                let ink = self.ink;
                div().w(px(self.width)).h(px(700.)).flex().flex_col().child(
                    list(self.state.clone(), move |ix, _, _| match ix {
                        0 => div()
                            .debug_selector(|| "visual-wrap".into())
                            .w_full()
                            .child(super::super::Visual::of(&block, ink).expect("visual block"))
                            .into_any_element(),
                        _ => div()
                            .debug_selector(|| "after-prose".into())
                            .w_full()
                            .h(px(24.))
                            .child("Disabling Nx Cloud was a sound call.")
                            .into_any_element(),
                    })
                    .size_full(),
                )
            }
        }

        let svg = r#"<svg viewBox="0 0 880 256" font-family="system-ui, -apple-system, sans-serif"><rect x="16" y="36" width="182" height="68" fill="var(--surface)" stroke="var(--amber)"/><rect x="16" y="164" width="182" height="68" fill="var(--surface)" stroke="var(--blue)"/></svg>"#;
        let block = Arc::new(Block::Visual(VisualBlock {
            id: "v-1".into(),
            title: "Zeroh".into(),
            revision: 1,
            blocks: vec![Component::Svg(SvgBlock {
                title: Some("Zeroh today".into()),
                svg: svg.into(),
            })],
        }));
        let ink = VisualInk::of(&derive_theme(&DEFAULT_APPEARANCE));

        for scale_factor in [1.0_f32, 1.5, 2.0] {
            for width in [960., 720., 520., 360.] {
                let block = block.clone();
                let (_, cx) = cx.add_window_view(move |_, _| Host {
                    width,
                    state: ListState::new(2, ListAlignment::Top, px(200.)),
                    block,
                    ink,
                });
                cx.simulate_scale_factor_change(scale_factor);
                cx.update(|window, _| window.refresh());
                cx.run_until_parked();
                let wrap = cx.debug_bounds("visual-wrap").expect("visual wrapper");
                let svg_box = cx.debug_bounds("visual-svg-frame").expect("svg frame");
                let after = cx.debug_bounds("after-prose").expect("following prose");
                let scale = cx.update(|window, _| window.scale_factor());
                let expected_w = (width - 30.).min(DRAW_WIDTH);
                let expected_h = expected_w * (256. / 880.);
                assert!(
                    (f32::from(svg_box.size.width) - expected_w).abs() <= 2.,
                    "width={width} scale={scale}: got svg width {:?}, expected ~{expected_w}",
                    svg_box.size.width
                );
                assert!(
                    (f32::from(svg_box.size.height) - expected_h).abs() <= 2.,
                    "width={width} scale={scale}: got svg height {:?}, expected ~{expected_h}",
                    svg_box.size.height
                );
                assert!(
                    svg_box.bottom() <= wrap.bottom(),
                    "width={width} scale={scale}: svg bottom {:?} overflows card bottom {:?}",
                    svg_box.bottom(),
                    wrap.bottom()
                );
                assert!(
                    after.origin.y >= wrap.bottom(),
                    "width={width} scale={scale}: prose top {:?} overlaps card bottom {:?}",
                    after.origin.y,
                    wrap.bottom()
                );
            }
        }
    }

    #[test]
    fn tall_and_broken_svgs_cap_height_or_fail_cleanly() {
        let renderer = SvgRenderer::new(Arc::new(IconAssets));
        let tall =
            br#"<svg viewBox="0 0 100 400"><rect width="100" height="400" fill="red"/></svg>"#;
        let decoded = drawn_svg(tall, &renderer, Some((DRAW_WIDTH, DRAW_HEIGHT)), 2.)
            .expect("tall svg decodes");
        assert!(
            decoded.height <= DRAW_HEIGHT + 0.5,
            "got {}",
            decoded.height
        );
        assert!(decoded.width <= DRAW_WIDTH + 0.5, "got {}", decoded.width);
        let huge = br#"<svg viewBox="0 0 10000 10000"><rect width="10000" height="10000" fill="red"/></svg>"#;
        let fitted = drawn_svg(huge, &renderer, Some((DRAW_WIDTH, DRAW_HEIGHT)), 1.)
            .expect("huge svg decodes in one fitted pass");
        assert!((fitted.width - DRAW_HEIGHT).abs() <= 0.5);
        assert!((fitted.height - DRAW_HEIGHT).abs() <= 0.5);
        assert!(fitted.image.size(0).width.0 <= DRAW_HEIGHT as i32 + 1);
        assert!(
            drawn_svg(
                b"<svg width=\"0\" height=\"0\"></svg>",
                &renderer,
                Some((DRAW_WIDTH, DRAW_HEIGHT)),
                1.
            )
            .is_err()
        );
        assert!(
            drawn_svg(
                b"<svg><broken",
                &renderer,
                Some((DRAW_WIDTH, DRAW_HEIGHT)),
                1.
            )
            .is_err()
        );
    }

    #[gpui::test]
    fn text_drawing_defers_while_fonts_warm_without_caching_failure(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, Render, StatefulInteractiveElement};

        struct Host {
            block: SvgBlock,
            clicks: usize,
        }

        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let ink = VisualInk::of(&derive_theme(&DEFAULT_APPEARANCE));
                div()
                    .w(px(640.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("interactive-while-warming")
                            .debug_selector(|| "interactive-while-warming".into())
                            .h(px(28.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clicks += 1;
                                cx.notify();
                            }))
                            .child(format!("clicks={}", self.clicks)),
                    )
                    .child(drawing(&self.block, Some("Chart"), &ink, window, cx))
            }
        }

        let renderer = cx.update(|cx| {
            let renderer = cx.svg_renderer();
            renderer.begin_warming_fonts();
            renderer
        });
        assert!(!renderer.fonts_ready());
        assert!(renderer.is_warming_fonts());
        let (view, cx) = cx.add_window_view(|_, _| Host {
            block: SvgBlock {
                title: Some("Chart".into()),
                svg: r#"<svg viewBox="0 0 240 80"><text x="12" y="40" font-size="16">Hello</text></svg>"#
                    .into(),
            },
            clicks: 0,
        });
        cx.run_until_parked();
        assert!(
            !renderer.fonts_ready(),
            "text SVG must not initialize enriched_fontdb on the UI thread while warming"
        );
        assert!(cx.debug_bounds("visual-svg-warming").is_some());
        assert!(cx.debug_bounds("visual-svg-frame").is_none());
        assert!(
            cx.update(|_, cx| cx.default_global::<Drawings>().0.is_empty()),
            "warming frame must not cache None or failure in Drawings"
        );
        let button = cx
            .debug_bounds("interactive-while-warming")
            .expect("interactive control");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |host, _| host.clicks), 1);
        let warm_renderer = renderer.clone();
        std::thread::spawn(move || warm_renderer.warm_fonts())
            .join()
            .expect("background font warm");
        assert!(renderer.fonts_ready());
        assert!(!renderer.is_warming_fonts());
        cx.update(|_, cx| cx.refresh_windows());
        cx.run_until_parked();
        assert!(cx.debug_bounds("visual-svg-frame").is_some());
        assert!(cx.debug_bounds("visual-svg-warming").is_none());
    }
}
