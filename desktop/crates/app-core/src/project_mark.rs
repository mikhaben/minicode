use std::rc::Rc;

use gpui::{
    AnyElement, App, Global, InteractiveElement, IntoElement, ParentElement, Pixels, Styled, div,
    px,
};
use minicode_app_client::rules::appearance::{ProjectIcon, ProjectMark};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::{MascotGlyph, paint_color};

type LogoRenderer = Rc<dyn Fn(&str, Pixels, &App) -> Option<AnyElement>>;

struct ProjectLogoRenderer(LogoRenderer);

impl Global for ProjectLogoRenderer {}

pub fn install_project_logo_renderer(
    hook: impl Fn(&str, Pixels, &App) -> Option<AnyElement> + 'static,
    cx: &mut App,
) {
    cx.set_global(ProjectLogoRenderer(Rc::new(hook)));
}

pub fn has_project_logo_renderer(cx: &App) -> bool {
    cx.has_global::<ProjectLogoRenderer>()
}

fn render_logo(project: &str, side: Pixels, cx: &App) -> Option<AnyElement> {
    let Some(hook) = cx
        .try_global::<ProjectLogoRenderer>()
        .map(|global| global.0.clone())
    else {
        tracing::error!(
            event = "project_mark.missing_logo_renderer",
            "project logo renderer hook was not registered"
        );
        debug_assert!(false, "project logo renderer hook was not registered");
        return None;
    };
    hook(project, side, cx)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarkPlace {
    Sidebar,
    Leading,
    Segment(gpui::Hsla),
}

const MASCOT_OPTICAL_SHARE: f32 = 12. / 14.;

fn project_icon(icon: ProjectIcon) -> HugeIcon {
    match icon {
        ProjectIcon::Code => HugeIcon::SourceCode,
        ProjectIcon::Globe => HugeIcon::Globe,
        ProjectIcon::Rocket => HugeIcon::Rocket,
        ProjectIcon::Book => HugeIcon::Book,
        ProjectIcon::Terminal => HugeIcon::Terminal,
        ProjectIcon::Package => HugeIcon::Package,
        ProjectIcon::Flask => HugeIcon::TestTube,
        ProjectIcon::Database => HugeIcon::Database,
        ProjectIcon::Phone => HugeIcon::Smartphone,
        ProjectIcon::Palette => HugeIcon::Palette,
    }
}

pub fn project_mark(
    mark: &ProjectMark,
    size: Pixels,
    place: MarkPlace,
    cx: &App,
) -> Option<AnyElement> {
    let (selector, drawn) = match mark {
        ProjectMark::Icon { icon, color } => (
            format!("project-mark-icon-{}", icon.id()),
            Icon::new(project_icon(*icon), size, paint_color(color)).into_any_element(),
        ),
        ProjectMark::Mascot { mascot, color } => (
            format!("project-mark-mascot-{}", mascot.name),
            MascotGlyph::new(
                mascot,
                px((f32::from(size) * MASCOT_OPTICAL_SHARE).round()),
                paint_color(color),
            )
            .into_any_element(),
        ),
        ProjectMark::Logo { project } => match render_logo(project, size, cx) {
            Some(logo) => (
                "project-mark-logo".to_owned(),
                div()
                    .size(size)
                    .rounded(RADIUS_DESKTOP.xs)
                    .overflow_hidden()
                    .child(logo)
                    .into_any_element(),
            ),
            None => return unmarked(size, place, cx),
        },
        ProjectMark::None => return unmarked(size, place, cx),
    };
    Some(slot(selector, size, drawn))
}

fn unmarked(size: Pixels, place: MarkPlace, cx: &App) -> Option<AnyElement> {
    let ink = match place {
        MarkPlace::Sidebar => return None,
        MarkPlace::Leading => minicode_ui::theme(cx).text_secondary,
        MarkPlace::Segment(ink) => ink,
    };
    Some(slot(
        "project-mark-folder".to_owned(),
        size,
        Icon::new(HugeIcon::Folder, size, ink).into_any_element(),
    ))
}

fn slot(selector: String, size: Pixels, drawn: AnyElement) -> AnyElement {
    div()
        .debug_selector(move || selector)
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .child(drawn)
        .into_any_element()
}
