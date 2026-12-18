use gpui::{AnyElement, App, Hsla, SharedString, Window, div, prelude::*, px};
use minicode_theme::{MiniTokens, Theme};

use crate::forge_mark::forge_mark;
use crate::icon::{HugeIcon, Icon, LucideIcon};

pub const REFERENCE_ICON: f32 = 14.;
pub const REFERENCE_GAP: f32 = 6.;
pub const BADGE: f32 = 7.;
pub const BADGE_RING: f32 = 1.5;
pub const BADGE_INSET: f32 = 2.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkTone {
    Open,
    Merged,
    Closed,
    Draft,
    Failed,
    Running,
}

impl LinkTone {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Draft => "draft",
            Self::Failed => "failed",
            Self::Running => "running",
        }
    }

    fn ink(self, theme: &Theme) -> Hsla {
        match self {
            Self::Open => theme.done,
            Self::Merged => theme.command,
            Self::Closed | Self::Failed => theme.failed,
            Self::Draft => theme.text_tertiary,
            Self::Running => theme.text_secondary,
        }
    }

    fn minibot_ink(self, theme: &MiniTokens) -> Hsla {
        match self {
            Self::Open => theme.ok,
            Self::Merged => theme.tone1,
            Self::Closed | Self::Failed => theme.attn,
            Self::Draft => theme.ink3,
            Self::Running => theme.ink2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkStatus {
    pub tone: LinkTone,
}

pub trait LinkReferences {
    fn forge(&self, target: &str) -> Option<SharedString>;
    fn status(&self, target: &str, cx: &App) -> Option<LinkStatus>;
    fn seen(&self, target: &str, window: &mut Window, cx: &mut App);
}

pub(super) fn reference_mark(
    forge: Option<&str>,
    website: Option<&str>,
    file: bool,
    mark: Hsla,
    link: Hsla,
    status: Option<LinkStatus>,
    cx: &App,
) -> AnyElement {
    let web = forge.is_none();
    let website_selector = website.map(|path| format!("markdown-link-website-{path}"));
    div()
        .debug_selector(move || {
            if !file
                && web
                && let Some(selector) = &website_selector
            {
                return selector.clone();
            }
            if file {
                "markdown-link-file"
            } else if web {
                "markdown-link-web"
            } else {
                "markdown-link-forge"
            }
            .into()
        })
        .relative()
        .size(px(REFERENCE_ICON))
        .child(match (forge, website) {
            (Some(forge), _) => forge_mark(forge, px(REFERENCE_ICON), mark),
            (None, Some(website)) if !file => gpui::svg()
                .path(website)
                .size(px(REFERENCE_ICON))
                .text_color(mark)
                .into_any_element(),
            (None, _) if file => {
                Icon::new(LucideIcon::FolderSymlink, px(REFERENCE_ICON), link).into_any_element()
            }
            (None, _) => Icon::new(HugeIcon::Globe, px(REFERENCE_ICON), link).into_any_element(),
        })
        .children(forge.and(status).map(|status| badge(status, cx)))
        .into_any_element()
}

fn badge(status: LinkStatus, cx: &App) -> AnyElement {
    let selector = format!("markdown-link-status-{}", status.tone.name());
    let (surface, ink) = match cx.try_global::<MiniTokens>() {
        Some(theme) => (theme.bg, status.tone.minibot_ink(theme)),
        None => {
            let theme = crate::theme(cx);
            (theme.bg, status.tone.ink(theme))
        }
    };
    div()
        .debug_selector(move || selector.clone())
        .absolute()
        .right(px(-BADGE_INSET - BADGE_RING))
        .bottom(px(-BADGE_INSET - BADGE_RING))
        .size(px(BADGE + BADGE_RING * 2.))
        .rounded_full()
        .border(px(BADGE_RING))
        .border_color(surface)
        .bg(ink)
        .into_any_element()
}
