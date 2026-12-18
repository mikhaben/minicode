mod names;

use std::borrow::Cow;

use gpui::{
    App, AssetSource, Hsla, InteractiveElement, IntoElement, Pixels, RenderOnce, SharedString,
    Styled, Window, svg,
};

pub use names::{HugeIcon, LucideIcon};

pub const AUTOMATION_ICON: HugeIcon = HugeIcon::Zap;
pub const HUGEICONS_STROKE: f32 = 1.75;
pub const LUCIDE_STROKE: f32 = 2.;

const PREFIX: &str = "icons/";
const STROKE_SEPARATOR: char = '@';

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Huge(HugeIcon),
    Lucide(LucideIcon),
}

impl From<HugeIcon> for Glyph {
    fn from(icon: HugeIcon) -> Self {
        Glyph::Huge(icon)
    }
}

impl From<LucideIcon> for Glyph {
    fn from(icon: LucideIcon) -> Self {
        Glyph::Lucide(icon)
    }
}

impl Glyph {
    pub fn all() -> impl Iterator<Item = Glyph> {
        HugeIcon::ALL
            .iter()
            .copied()
            .map(Glyph::Huge)
            .chain(LucideIcon::ALL.iter().copied().map(Glyph::Lucide))
    }

    pub const fn path(self) -> &'static str {
        match self {
            Glyph::Huge(icon) => icon.path(),
            Glyph::Lucide(icon) => icon.path(),
        }
    }

    pub const fn svg(self) -> &'static [u8] {
        match self {
            Glyph::Huge(icon) => icon.svg(),
            Glyph::Lucide(icon) => icon.svg(),
        }
    }

    pub const fn default_stroke(self) -> f32 {
        match self {
            Glyph::Huge(_) => HUGEICONS_STROKE,
            Glyph::Lucide(_) => LUCIDE_STROKE,
        }
    }

    pub fn asset_path(self, stroke: f32) -> SharedString {
        if stroke == self.default_stroke() {
            SharedString::new_static(self.path())
        } else {
            SharedString::from(format!("{}{STROKE_SEPARATOR}{stroke}", self.path()))
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum IconAssetError {
    #[error("icon asset {path}: stroke width {stroke:?} is not a positive number")]
    Stroke { path: String, stroke: String },
}

pub fn load_asset(path: &str) -> Result<Option<Cow<'static, [u8]>>, IconAssetError> {
    if let Some(mark) = crate::website_icons::load_asset(path) {
        return Ok(Some(mark));
    }
    if let Some(svg) = crate::file_icon::load_asset(path) {
        return Ok(Some(Cow::Borrowed(svg)));
    }
    if let Some(mark) = crate::harness::load_asset(path) {
        return Ok(Some(mark));
    }
    if let Some(mark) = crate::forge_mark::load_asset(path) {
        return Ok(Some(mark));
    }
    if !path.starts_with(PREFIX) {
        return Ok(None);
    }
    let (file, stroke) = match path.split_once(STROKE_SEPARATOR) {
        Some((file, stroke)) => (file, Some(stroke)),
        None => (path, None),
    };
    let Some(glyph) = Glyph::all().find(|glyph| glyph.path() == file) else {
        return Ok(None);
    };
    let Some(stroke) = stroke else {
        return Ok(Some(Cow::Borrowed(glyph.svg())));
    };
    let width = stroke
        .parse::<f32>()
        .ok()
        .filter(|width| width.is_finite() && *width > 0.)
        .ok_or_else(|| IconAssetError::Stroke {
            path: path.to_owned(),
            stroke: stroke.to_owned(),
        })?;
    let text = String::from_utf8_lossy(glyph.svg()).replace(
        &format!("stroke-width=\"{}\"", glyph.default_stroke()),
        &format!("stroke-width=\"{width}\""),
    );
    Ok(Some(Cow::Owned(text.into_bytes())))
}

pub fn list_assets(path: &str) -> Vec<SharedString> {
    Glyph::all()
        .map(Glyph::path)
        .filter(|asset| asset.starts_with(path))
        .map(SharedString::new_static)
        .collect()
}

pub struct IconAssets;

impl AssetSource for IconAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(load_asset(path)?)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(list_assets(path))
    }
}

#[derive(Clone, IntoElement)]
pub struct Icon {
    glyph: Glyph,
    size: Pixels,
    color: Hsla,
    stroke: f32,
    group_hover: Option<(SharedString, Hsla)>,
    rotation: f32,
}

impl Icon {
    pub fn new(glyph: impl Into<Glyph>, size: Pixels, color: Hsla) -> Self {
        let glyph = glyph.into();
        Self {
            glyph,
            size,
            color,
            stroke: glyph.default_stroke(),
            group_hover: None,
            rotation: 0.,
        }
    }

    pub fn group_hover_color(mut self, group: impl Into<SharedString>, color: Hsla) -> Self {
        self.group_hover = Some((group.into(), color));
        self
    }

    pub fn stroke(mut self, width: f32) -> Self {
        self.stroke = width;
        self
    }

    pub fn rotate(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let icon = svg()
            .path(self.glyph.asset_path(self.stroke))
            .size(self.size)
            .with_transformation(gpui::Transformation::rotate(gpui::Radians(self.rotation)))
            .flex_none()
            .text_color(self.color);
        match self.group_hover {
            Some((group, color)) => icon.group_hover(group, move |style| style.text_color(color)),
            None => icon,
        }
    }
}
