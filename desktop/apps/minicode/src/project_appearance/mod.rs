pub mod assets;
pub mod background;
pub mod controls;
pub mod logo_image;
pub mod logos;
pub mod metadata;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gpui::{AnyElement, App, Global, IntoElement, Pixels, Styled};
use minicode_ui::icon::{HugeIcon, Icon};

pub use minicode_app_core::project_mark::{MarkPlace, project_mark};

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
