use super::*;

#[gpui::test]
fn file_drop_highlight_matches_the_composer_surface(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    for text in ["", "A multiline draft\nwith a second line"] {
        host.update(cx, |host, cx| {
            host.composer
                .update(cx, |composer, cx| composer.set_text(text, cx))
        });
        cx.run_until_parked();
        let surface = cx.debug_bounds("composer-pill").expect("composer surface");
        cx.simulate_event(FileDropEvent::Entered {
            position: surface.center(),
            paths: ExternalPaths(vec![std::path::PathBuf::from("/synthetic/file.txt")].into()),
        });
        cx.run_until_parked();
        let highlight = cx.debug_bounds("composer-drop").expect("drop highlight");
        assert_eq!(
            highlight, surface,
            "the file-drop outline must follow the composer bounds"
        );
        cx.update(|window, _| {
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            let matching: Vec<_> = quads
                .iter()
                .filter(|quad| quad.bounds == surface.scale(scale))
                .collect();
            assert!(
                matching.len() >= 2,
                "surface and active drop highlight must paint"
            );
            assert_eq!(
                matching
                    .first()
                    .expect("composer surface paint")
                    .corner_radii,
                matching.last().expect("drop highlight paint").corner_radii,
                "the file-drop outline must follow the composer corner radius"
            );
        });
        cx.simulate_event(FileDropEvent::Exited);
    }
}
