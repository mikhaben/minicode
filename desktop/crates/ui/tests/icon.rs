use std::sync::Arc;

use gpui::SvgRenderer;
use minicode_ui::icon::{
    Glyph, HugeIcon, IconAssetError, IconAssets, LucideIcon, list_assets, load_asset,
};

fn text(path: &str) -> String {
    let bytes = load_asset(path)
        .expect("a valid icon path")
        .expect("a known icon");
    String::from_utf8(bytes.into_owned()).expect("utf-8 svg")
}

mod ui {
    mod icon {
        use super::super::*;

        #[test]
        fn every_glyph_rasterizes_to_visible_pixels() {
            let renderer = SvgRenderer::new(Arc::new(IconAssets));
            let blank: Vec<&str> = Glyph::all()
                .filter(|glyph| {
                    renderer
                        .render_single_frame(glyph.svg(), 1.)
                        .ok()
                        .and_then(|image| {
                            image.as_bytes(0).map(|bytes| bytes.iter().all(|b| *b == 0))
                        })
                        .unwrap_or(true)
                })
                .map(Glyph::path)
                .collect();
            assert_eq!(blank, Vec::<&str>::new());
            assert_eq!(
                Glyph::all().count(),
                HugeIcon::ALL.len() + LucideIcon::ALL.len()
            );
        }

        #[test]
        fn a_stroke_suffix_rewrites_every_stroke_width() {
            let huge = Glyph::from(HugeIcon::Plus);
            assert_eq!(huge.asset_path(1.75).as_ref(), "icons/hugeicons/add-01.svg");
            let thick = text(&huge.asset_path(2.25));
            assert!(thick.contains("stroke-width=\"2.25\""), "{thick}");
            assert!(!thick.contains("stroke-width=\"1.75\""), "{thick}");
            let lucide = text("icons/lucide/zap.svg@1.5");
            assert!(lucide.contains("stroke-width=\"1.5\""), "{lucide}");
            assert!(!lucide.contains("stroke-width=\"2\""), "{lucide}");
        }

        #[test]
        fn unknown_paths_are_not_icons_and_bad_strokes_are_refused() {
            assert_eq!(load_asset("fonts/inter.ttf"), Ok(None));
            assert_eq!(load_asset("icons/lucide/none.svg"), Ok(None));
            assert_eq!(
                load_asset("icons/lucide/zap.svg@-1"),
                Err(IconAssetError::Stroke {
                    path: "icons/lucide/zap.svg@-1".into(),
                    stroke: "-1".into()
                })
            );
            assert_eq!(list_assets("icons/lucide/").len(), LucideIcon::ALL.len());
        }

        #[test]
        fn minibots_live_screen_icons_map_to_their_lucide_files() {
            let live = [
                (LucideIcon::Zap, "zap"),
                (LucideIcon::Clock, "clock"),
                (LucideIcon::X, "x"),
                (LucideIcon::PanelLeft, "panel-left"),
                (LucideIcon::GitBranch, "git-branch"),
                (LucideIcon::FileText, "file-text"),
                (LucideIcon::Check, "check"),
                (LucideIcon::ArrowUp, "arrow-up"),
                (LucideIcon::ArrowDown, "arrow-down"),
                (LucideIcon::Archive, "archive"),
            ];
            for (icon, name) in live {
                assert_eq!(icon.path(), format!("icons/lucide/{name}.svg"));
            }
        }
    }
}
