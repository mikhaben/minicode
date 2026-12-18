use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{
    App, Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Render, SharedString, Styled,
    TestAppContext, VisualTestContext, Window, div, prelude::FluentBuilder, px,
};
use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::{
    a11y::Tree,
    markdown::{LinkReferences, LinkStatus, LinkTone, Markdown, MarkdownLook},
};

const PR: &str = "https://github.com/synthetic/repo/pull/7";
const TONES: [LinkTone; 6] = [
    LinkTone::Open,
    LinkTone::Merged,
    LinkTone::Closed,
    LinkTone::Draft,
    LinkTone::Failed,
    LinkTone::Running,
];

fn badge(tone: LinkTone) -> &'static str {
    match tone {
        LinkTone::Open => "markdown-link-status-open",
        LinkTone::Merged => "markdown-link-status-merged",
        LinkTone::Closed => "markdown-link-status-closed",
        LinkTone::Draft => "markdown-link-status-draft",
        LinkTone::Failed => "markdown-link-status-failed",
        LinkTone::Running => "markdown-link-status-running",
    }
}

#[derive(Default)]
struct References {
    statuses: RefCell<HashMap<String, LinkStatus>>,
    seen: RefCell<Vec<String>>,
}

impl LinkReferences for References {
    fn forge(&self, target: &str) -> Option<SharedString> {
        target
            .starts_with("https://github.com/")
            .then(|| "github".into())
    }

    fn status(&self, target: &str, _: &App) -> Option<LinkStatus> {
        self.statuses.borrow().get(target).copied()
    }

    fn seen(&self, target: &str, _: &mut Window, _: &mut App) {
        self.seen.borrow_mut().push(target.to_owned());
    }
}

struct Host {
    text: String,
    references: Option<Rc<References>>,
    clip: Option<Pixels>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let markdown = Markdown::new(
            "references",
            Document::new(&self.text).blocks().to_vec(),
            Rc::new(MarkdownLook::minicode(
                &derive_theme(&DEFAULT_APPEARANCE),
                "Menlo",
            )),
        )
        .link_root(Some("/synthetic"), None)
        .on_code_path(|_, _, _| {});
        let markdown = match &self.references {
            Some(references) => markdown.link_references(references.clone()),
            None => markdown,
        };
        div()
            .w(px(480.))
            .when_some(self.clip, |host, height| host.h(height).overflow_hidden())
            .child(markdown)
    }
}

fn mount(host: Host, cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (host, cx) = cx.add_window_view(|_, _| host);
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    (host, cx)
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn link(cx: &mut VisualTestContext, name: &str) -> [f64; 4] {
    redraw(cx);
    cx.update(|window, _| Tree::read(window))
        .expect("accessible frame")
        .measurements()
        .into_iter()
        .find(|node| node.control.role == "Link" && node.control.name == name)
        .map(|node| node.bounds)
        .unwrap_or_else(|| panic!("a link named {name}"))
}

fn near(a: Pixels, b: Pixels) -> bool {
    (f32::from(a) - f32::from(b)).abs() < 0.01
}

fn mark(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds("markdown-link-forge")
        .expect("the forge mark draws")
}

#[gpui::test]
fn authored_file_links_have_a_folder_link_mark_instead_of_a_web_globe(cx: &mut TestAppContext) {
    let (_, cx) = mount(
        Host {
            text: "[File](./src/main.rs) [Web](https://example.invalid/docs)".into(),
            references: Some(Rc::new(References::default())),
            clip: None,
        },
        cx,
    );
    let file = cx
        .debug_bounds("markdown-link-file")
        .expect("folder link mark");
    let web = cx.debug_bounds("markdown-link-web").expect("web globe");
    assert!(file.left() < web.left());
    assert!(cx.debug_bounds("markdown-link-forge").is_none());
}

#[gpui::test]
fn a_forge_link_draws_its_mark_and_a_badge_only_once_its_state_is_known(cx: &mut TestAppContext) {
    let references = Rc::new(References::default());
    let (_, cx) = mount(
        Host {
            text: format!("Opened [PR #7]({PR}) today."),
            references: Some(references.clone()),
            clip: None,
        },
        cx,
    );
    let icon = mark(cx);
    assert_eq!((icon.size.width, icon.size.height), (px(14.), px(14.)));
    for tone in TONES {
        assert!(
            cx.debug_bounds(badge(tone)).is_none(),
            "no {tone:?} badge before the state is known"
        );
    }
    let [left, _, _, _] = link(cx, "PR #7");
    assert!(
        (left - f64::from(f32::from(icon.left()))).abs() < 0.5,
        "the mark opens the link's own control: link at {left}, mark {icon:?}"
    );
    for tone in TONES {
        references
            .statuses
            .borrow_mut()
            .insert(PR.into(), LinkStatus { tone });
        redraw(cx);
        let drawn = cx
            .debug_bounds(badge(tone))
            .unwrap_or_else(|| panic!("the {tone:?} badge draws without a hover"));
        let (side, reach) = (px(7. + 1.5 * 2.), px(2. + 1.5));
        assert_eq!(drawn.size.width, side, "{tone:?}");
        assert!(
            near(drawn.right() - icon.right(), reach)
                && near(drawn.bottom() - icon.bottom(), reach),
            "the {tone:?} badge sits on the mark's bottom-right corner: {drawn:?} {icon:?}"
        );
        for other in TONES.into_iter().filter(|other| *other != tone) {
            assert!(
                cx.debug_bounds(badge(other)).is_none(),
                "{other:?} with {tone:?}"
            );
        }
    }
    assert_eq!(mark(cx), icon, "a state arriving never moves the link");
}

#[gpui::test]
fn a_plain_web_link_has_a_globe_without_a_status_badge_or_status_read(cx: &mut TestAppContext) {
    let references = Rc::new(References::default());
    let (host, cx) = mount(
        Host {
            text: "Read [the docs](https://example.invalid/docs) first.".into(),
            references: Some(references.clone()),
            clip: None,
        },
        cx,
    );
    let with_references = link(cx, "the docs");
    assert!(cx.debug_bounds("markdown-link-forge").is_none());
    let web = cx
        .debug_bounds("markdown-link-web")
        .expect("web glyph before the label");
    assert_eq!((web.size.width, web.size.height), (px(14.), px(14.)));
    assert!((with_references[0] - f64::from(f32::from(web.left()))).abs() < 0.5);
    for tone in TONES {
        assert!(cx.debug_bounds(badge(tone)).is_none());
    }
    host.update(cx, |host, cx| {
        host.references = None;
        cx.notify();
    });
    let without_references = link(cx, "the docs");
    assert_eq!(without_references[0], with_references[0]);
    assert!(without_references[2] < with_references[2]);
    assert!(cx.debug_bounds("markdown-link-web").is_none());
    assert!(references.seen.borrow().is_empty());
}

#[gpui::test]
fn only_a_forge_link_inside_the_visible_area_is_reported_seen(cx: &mut TestAppContext) {
    let references = Rc::new(References::default());
    let (host, cx) = mount(
        Host {
            text: format!("First.\n\nSecond.\n\nThird.\n\nFourth.\n\nSee [PR #7]({PR})."),
            references: Some(references.clone()),
            clip: Some(px(24.)),
        },
        cx,
    );
    redraw(cx);
    assert!(
        references.seen.borrow().is_empty(),
        "a link laid out below the clip is not in view"
    );
    host.update(cx, |host, cx| {
        host.clip = None;
        cx.notify();
    });
    redraw(cx);
    assert!(references.seen.borrow().iter().any(|seen| seen == PR));
}
