use std::rc::Rc;

use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    div, px,
};
use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::markdown::{Markdown, MarkdownLook};
use minicode_ui::mermaid::{DIAGRAMS_KEPT, Diagrams, diagram_look};

struct Host {
    document: Document,
    look: Rc<MarkdownLook>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(480.)).child(Markdown::new(
            "reply",
            self.document.blocks().to_vec(),
            self.look.clone(),
        ))
    }
}

const FLOW: &str = "```mermaid\nflowchart LR\n  A --> B\n```\n";

fn minicode() -> MarkdownLook {
    MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Menlo")
}

fn mount<'a>(
    text: &str,
    look: MarkdownLook,
    cx: &'a mut TestAppContext,
) -> &'a mut VisualTestContext {
    let host = Host {
        document: Document::new(text),
        look: Rc::new(look),
    };
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (_, cx) = cx.add_window_view(move |_, _| host);
    cx.run_until_parked();
    cx
}

mod ui {
    mod mermaid {
        use super::super::*;

        #[gpui::test]
        fn a_closed_mermaid_fence_draws_its_diagram_in_place_of_the_code(cx: &mut TestAppContext) {
            let cx = mount(FLOW, minicode(), cx);
            let diagram = cx
                .debug_bounds("markdown-mermaid")
                .expect("the diagram is drawn");
            assert!(diagram.size.height > px(24.), "{diagram:?}");
            assert!(cx.debug_bounds("markdown-code-header").is_none());
        }

        #[gpui::test]
        fn a_diagram_wider_than_the_reply_keeps_its_size_and_scrolls_sideways(
            cx: &mut TestAppContext,
        ) {
            let chain = (0..14)
                .map(|step| format!("  S{step}[Step number {step}] --> S{}", step + 1))
                .collect::<Vec<_>>()
                .join("\n");
            let cx = mount(
                &format!("```mermaid\nflowchart LR\n{chain}\n```\n"),
                minicode(),
                cx,
            );
            let frame = cx
                .debug_bounds("markdown-mermaid")
                .expect("the diagram is drawn");
            assert_eq!(
                frame.size.width,
                px(480.),
                "the frame keeps the reply's width"
            );
            let svg = cx.update(|_, cx| cx.svg_renderer());
            let look = diagram_look(&derive_theme(&DEFAULT_APPEARANCE));
            let code = format!("flowchart LR\n{chain}");
            let drawn = Diagrams::default()
                .get(&code, &look, &svg, 2.)
                .expect("the chain draws");
            assert!(
                drawn.size().0 > 480.,
                "the picture stays wider: {:?}",
                drawn.size()
            );
        }

        #[gpui::test]
        fn a_streaming_or_broken_diagram_stays_its_code(cx: &mut TestAppContext) {
            let cx = mount("```mermaid\nflowchart LR\n  A --> B\n", minicode(), cx);
            assert!(cx.debug_bounds("markdown-mermaid").is_none());
            assert!(cx.debug_bounds("markdown-code-header").is_some());
        }

        #[gpui::test]
        fn a_diagram_the_renderer_refuses_shows_its_code(cx: &mut TestAppContext) {
            let cx = mount("```mermaid\nnot a diagram\n```\n", minicode(), cx);
            assert!(cx.debug_bounds("markdown-mermaid").is_none());
            assert!(cx.debug_bounds("markdown-code-header").is_some());
            assert!(cx.debug_bounds("markdown-code-icon").is_some());
            assert!(
                cx.debug_bounds("markdown-code-gutter").is_none(),
                "the diagram's code shows without line numbers, as React's shell does"
            );
        }

        #[gpui::test]
        fn minibot_never_draws_diagrams(cx: &mut TestAppContext) {
            let cx = mount(
                FLOW,
                MarkdownLook::minibot(&minibot_tokens(MiniMode::Night)),
                cx,
            );
            assert!(cx.debug_bounds("markdown-mermaid").is_none());
        }

        #[gpui::test]
        fn the_drawn_diagrams_are_bounded(cx: &mut TestAppContext) {
            let svg = cx.update(|cx| cx.svg_renderer());
            let mut diagrams = Diagrams::default();
            let look = diagram_look(&derive_theme(&DEFAULT_APPEARANCE));
            for index in 0..DIAGRAMS_KEPT + 4 {
                let code = format!("flowchart LR\n  A{index} --> B");
                assert!(diagrams.get(&code, &look, &svg, 2.).is_some());
            }
            assert_eq!(diagrams.len(), DIAGRAMS_KEPT);
        }

        #[gpui::test]
        fn mermaid_diagram_stays_non_blocking_while_fonts_warm_and_draws_after_refresh(
            cx: &mut TestAppContext,
        ) {
            use gpui::{InteractiveElement, StatefulInteractiveElement};

            struct Interactive {
                document: Document,
                look: Rc<MarkdownLook>,
                clicks: usize,
            }

            impl Render for Interactive {
                fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                    div()
                        .w(px(640.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("mermaid-click-target")
                                .debug_selector(|| "mermaid-click-target".into())
                                .h(px(28.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clicks += 1;
                                    cx.notify();
                                }))
                                .child(format!("clicks={}", self.clicks)),
                        )
                        .child(Markdown::new(
                            "mermaid-warming",
                            self.document.blocks().to_vec(),
                            self.look.clone(),
                        ))
                }
            }

            let renderer = cx.update(|cx| {
                cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
                let renderer = cx.svg_renderer();
                renderer.begin_warming_fonts();
                renderer
            });
            assert!(!renderer.fonts_ready());
            let (view, cx) = cx.add_window_view(|_, _| Interactive {
                document: Document::new(FLOW),
                look: Rc::new(minicode()),
                clicks: 0,
            });
            cx.run_until_parked();
            assert!(
                !renderer.fonts_ready(),
                "mermaid diagram must not initialize enriched_fontdb on the UI thread while warming"
            );
            assert!(cx.debug_bounds("markdown-mermaid-warming").is_some());
            assert!(cx.debug_bounds("markdown-mermaid").is_none());
            assert!(cx.debug_bounds("markdown-code-header").is_none());
            let button = cx
                .debug_bounds("mermaid-click-target")
                .expect("interactive button");
            cx.simulate_click(button.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(view.read_with(cx, |view, _| view.clicks), 1);
            let warm_renderer = renderer.clone();
            std::thread::spawn(move || warm_renderer.warm_fonts())
                .join()
                .expect("background font warm");
            assert!(renderer.fonts_ready());
            cx.update(|_, cx| cx.refresh_windows());
            cx.run_until_parked();
            assert!(cx.debug_bounds("markdown-mermaid").is_some());
            assert!(cx.debug_bounds("markdown-mermaid-warming").is_none());
        }
    }
}
