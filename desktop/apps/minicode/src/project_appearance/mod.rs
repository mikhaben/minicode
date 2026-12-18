pub mod assets;
pub mod background;
pub mod controls;
pub mod logo_image;
pub mod logos;
pub mod metadata;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Global, InteractiveElement, IntoElement, ParentElement, Pixels, Styled, div,
    px,
};
use minicode_app_client::rules::appearance::{ProjectIcon, ProjectMark};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::{MascotGlyph, paint_color};

#[derive(Clone)]
pub struct ProjectImages(pub Rc<RefCell<assets::ProjectAssets>>);

impl Global for ProjectImages {}

pub fn init(store: crate::settings::PreferencesStore, root: &Path, cx: &mut App) {
    cx.set_global(ProjectImages(Rc::new(RefCell::new(
        assets::ProjectAssets::new(store, root),
    ))));
    logos::init(root, cx);
}

pub fn logo(project: &str, side: Pixels, cx: &App) -> Option<AnyElement> {
    use gpui::{ObjectFit, StyledImage};
    let failed = minicode_ui::theme(cx).failed;
    let path = match logos::shown(project, cx)? {
        logos::Shown::Reading => return None,
        logos::Shown::Failed => {
            return Some(Icon::new(HugeIcon::CircleAlert, side, failed).into_any_element());
        }
        logos::Shown::Read(path) => path,
    };
    Some(
        minicode_ui::photos::resource_img(path)
            .size(side)
            .object_fit(ObjectFit::Contain)
            .with_fallback(move || {
                minicode_ui::icon::Icon::new(minicode_ui::icon::HugeIcon::CircleAlert, side, failed)
                    .into_any_element()
            })
            .into_any_element(),
    )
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
        ProjectMark::Logo { project } => match logo(project, size, cx) {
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
