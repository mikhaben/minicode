#[cfg(target_os = "macos")]
mod backdrop_source {
    use gpui::{
        Background, Bounds, ContentMask, DevicePixels, Hsla, Quad, ScaledPixels, Scene,
        backdrop_filter_marker, black, green, point, size, transparent_black, white,
    };
    use gpui_apple::metal_renderer::{Context, MetalRenderer};

    const WIDTH: i32 = 200;
    const HEIGHT: i32 = 140;
    const GLASS_TOP: f32 = 40.;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(y)),
            size(ScaledPixels(width), ScaledPixels(height)),
        )
    }

    fn quad(bounds: Bounds<ScaledPixels>, background: Hsla, border_color: Hsla) -> Quad {
        Quad {
            bounds,
            content_mask: ContentMask {
                bounds: rect(0., 0., WIDTH as f32, HEIGHT as f32),
            },
            background: Background::from(background),
            border_color,
            ..Quad::default()
        }
    }

    #[test]
    fn glass_blurs_only_what_lies_behind_it_like_css_backdrop_filter() {
        let mut scene = Scene::default();
        let none = transparent_black();
        scene.insert_primitive(quad(
            rect(0., 0., WIDTH as f32, HEIGHT as f32),
            black(),
            none,
        ));
        scene.insert_primitive(quad(rect(0., 0., WIDTH as f32, GLASS_TOP), green(), none));
        scene.insert_primitive(quad(
            rect(20., GLASS_TOP, 160., 60.),
            none,
            backdrop_filter_marker(16., 1.),
        ));
        scene.finish();
        let image = MetalRenderer::new_headless(Context::default())
            .render_scene_to_image(&scene, size(DevicePixels(WIDTH), DevicePixels(HEIGHT)))
            .expect("headless render");
        let backdrop = [0, 0, 0];
        for y in [
            GLASS_TOP as u32,
            GLASS_TOP as u32 + 4,
            GLASS_TOP as u32 + 30,
        ] {
            let pixel = image.get_pixel(100, y).0;
            assert_eq!(
                [pixel[0], pixel[1], pixel[2]],
                backdrop,
                "glass row {y} took colour from the green band above it"
            );
        }
        let above = image.get_pixel(100, GLASS_TOP as u32 - 1).0;
        assert!(
            above[1] > 100 && above[0] == 0 && above[2] == 0,
            "the band above the glass is green, got {above:?}"
        );
    }

    const PILL_HEIGHT: f32 = 60.;
    const RETINA: f32 = 2.;

    fn floating_pill_lit_by_a_line_at(line_top: f32) -> u8 {
        let mut scene = Scene::default();
        let none = transparent_black();
        scene.insert_primitive(quad(
            rect(0., 0., WIDTH as f32, HEIGHT as f32),
            black(),
            none,
        ));
        scene.insert_primitive(quad(rect(0., line_top, WIDTH as f32, 2.), white(), none));
        let sigma = minicode_ui::glass_pill::FLOATING_BLUR.as_f32() * RETINA;
        scene.insert_primitive(quad(
            rect(20., GLASS_TOP, 160., PILL_HEIGHT),
            none,
            backdrop_filter_marker(sigma, 1.),
        ));
        scene.finish();
        let image = MetalRenderer::new_headless(Context::default())
            .render_scene_to_image(&scene, size(DevicePixels(WIDTH), DevicePixels(HEIGHT)))
            .expect("headless render");
        image
            .get_pixel(100, (GLASS_TOP + PILL_HEIGHT / 2.) as u32)
            .0[0]
    }

    #[test]
    fn text_scrolling_across_a_floating_pills_edge_does_not_flash_it() {
        let middle = floating_pill_lit_by_a_line_at(GLASS_TOP + PILL_HEIGHT / 2. - 1.);
        let edge = floating_pill_lit_by_a_line_at(GLASS_TOP);
        assert!(middle > 0, "the line shows through the glass");
        assert!(
            u16::from(edge) <= u16::from(middle) + 2,
            "a line on the pill's edge row flares it: edge {edge}, middle {middle}"
        );
    }
}
