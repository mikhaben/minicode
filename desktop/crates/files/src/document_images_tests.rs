use super::*;
use gpui::{TestAppContext, px};
use minicode_connection::machines::{MachineId, Machines};
use minicode_editor::search::SearchQuery;

#[gpui::test]
fn a_failed_document_image_finds_its_alt_and_names_its_resolved_file(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let (preview, cx) = super::super::tests::preview(cx);
    let machines = cx.new(|_| {
        Machines::new(
            runtime.handle().clone(),
            minicode_app_core::client_options::client_options(),
        )
    });
    let failed = cx.new(|cx| DocumentImage::new(None, cx));
    preview.update(cx, |preview, cx| {
        preview.rebuild("![  Logo  ](../assets/logo.png)", cx);
        let observing = cx.observe(&failed, |preview, _, cx| {
            preview.recount(cx);
            cx.notify();
        });
        preview.images = Some(DocumentImages {
            machine: Machine {
                machines,
                id: MachineId::local(),
            },
            path: "/synthetic/project/docs/readme.md".into(),
            root: "/synthetic/project".into(),
            loaded: HashMap::from([("../assets/logo.png".into(), (failed, observing))]),
        });
        let Block::Paragraph(inlines) = &preview.blocks()[0].block else {
            panic!("image paragraph");
        };
        let mut inline = inlines[0].clone();
        let renderer = preview.image_renderer(&super::super::look(cx), cx);
        let ImageContent::Alt { title } = renderer(&inline, px(13.)) else {
            panic!("failed alt");
        };
        assert_eq!(title.as_deref(), Some("/synthetic/project/assets/logo.png"));
        inline.image.as_mut().expect("image").title = Some("Explicit badge title".into());
        let ImageContent::Alt { title } = renderer(&inline, px(13.)) else {
            panic!("failed alt");
        };
        assert_eq!(title.as_deref(), Some("Explicit badge title"));
        drop(renderer);
        preview.find.open = true;
        preview.set_query(
            SearchQuery {
                search: "Logo".into(),
                ..Default::default()
            },
            cx,
        );
        assert_eq!(preview.find_label(), "1 of 1");
    });
}

#[gpui::test]
fn a_document_preview_renders_its_mermaid_fence_as_a_diagram(cx: &mut TestAppContext) {
    let (preview, cx) = super::super::tests::preview(cx);
    preview.update(cx, |preview, cx| {
        preview.rebuild("```mermaid\nflowchart LR\n  A --> B\n```\n", cx);
    });
    minicode_launch::testing::render_frame(cx);
    let diagram = cx
        .debug_bounds("markdown-mermaid")
        .expect("the preview's diagram");
    assert!(diagram.size.width > px(0.) && diagram.size.height > px(0.));
    assert!(cx.debug_bounds("markdown-code-header").is_none());
}
