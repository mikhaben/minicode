use super::*;
use crate::composer_menus::Machine;
use gpui::{AppContext, Entity, TestAppContext};
use minicode_connection::machines::{MachineId, Machines};
use minicode_display::mentions::ProjectFile;

struct Host {
    menus: Entity<ComposerMenus>,
    width: Pixels,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().w(self.width).child(self.menus.clone()))
    }
}

#[test]
fn folder_names_and_their_slashes_share_one_line_at_composer_widths() {
    use gpui::{PlatformTextSystem, TestDispatcher};
    use std::sync::Arc;

    let text = gpui_apple::AppleTextSystem::new();
    text.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ui/tests/fixtures/inter-latin-opsz-normal.ttf"
    )))])
    .expect("Inter test font");
    let mut app =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text));
    let cx = &mut app;
    let runtime = minicode_connection::runtime().expect("connection runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let menus = cx.new(|cx| {
            let mut menus = ComposerMenus::new(
                Machine {
                    machines,
                    id: MachineId::local(),
                },
                false,
                &[],
                cx.focus_handle(),
            );
            menus.context = Some(crate::composer_menus::MenuContext {
                session_id: None,
                project_id: None,
                harness: "pi".into(),
                project_cwd: "/synthetic/project".into(),
                execution_cwd: "/synthetic/project".into(),
            });
            menus.files = [".agents", "backend", "README.md"]
                .map(|name| ProjectFile {
                    name: name.into(),
                    path: format!("/synthetic/project/{name}"),
                    relative: name.into(),
                    is_dir: name != "README.md",
                })
                .to_vec();
            menus.files_listed = true;
            menus.trigger = Some(crate::composer_menus::Trigger::Mention(
                minicode_app_client::rules::skills::Token {
                    start: 0,
                    end: 1,
                    query: String::new(),
                },
            ));
            menus
        });
        Host {
            menus,
            width: px(480.),
        }
    });
    for width in [480., 240.] {
        host.update(cx, |host, cx| {
            host.width = px(width);
            cx.notify();
        });
        cx.run_until_parked();
        for index in 0..3 {
            let row = cx
                .debug_bounds(Box::leak(format!("mention-row-{index}").into_boxed_str()))
                .expect("folder picker row");
            let (glyphs, raster_fringe) = cx.update(|window, _| {
                let scale = window.scale_factor();
                let glyphs = window
                    .painted_glyph_bounds()
                    .into_iter()
                    .map(|bounds| {
                        gpui::Bounds::new(
                            gpui::point(px(bounds.left().0 / scale), px(bounds.top().0 / scale)),
                            gpui::size(
                                px(bounds.size.width.0 / scale),
                                px(bounds.size.height.0 / scale),
                            ),
                        )
                    })
                    .filter(|bounds| row.contains(&bounds.center()))
                    .collect::<Vec<_>>();
                (glyphs, px(2. / scale))
            });
            assert!(
                glyphs.len() >= 8,
                "row {index} at width {width}: {row:?}, glyphs {glyphs:?}"
            );
            let top = glyphs
                .iter()
                .map(|bounds| bounds.top())
                .min()
                .expect("painted name and slash");
            let bottom = glyphs
                .iter()
                .map(|bounds| bounds.bottom())
                .max()
                .expect("painted name and slash");
            assert!(
                bottom - top <= px(13.) + raster_fringe,
                "folder row {index} at width {width} occupies {} px of vertical ink, not one line",
                f32::from(bottom - top),
            );
        }
    }
}
