use crate::a11y::Named;
use gpui::{
    App, Bounds, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    SharedString, Styled, Window, canvas, div, fill, point, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::pairing_qr::{QrModules, qr_path};
use minicode_protocol::auth::PairingQr;
use minicode_theme::{MiniTokens, QR_INK, QR_PAPER, RADIUS_DESKTOP, Theme};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QrLook {
    pub side: Pixels,
    pub radius: Pixels,
    pub paper: Hsla,
    pub ink: Hsla,
    pub symbol_paper: Option<Hsla>,
    pub expired_opacity: f32,
}

impl QrLook {
    pub fn minicode(_: &Theme) -> Self {
        Self {
            side: px(212.),
            radius: RADIUS_DESKTOP.lg,
            paper: QR_PAPER.into(),
            ink: QR_INK.into(),
            symbol_paper: None,
            expired_opacity: 0.12,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            side: px(196.),
            radius: tokens.r_sm,
            paper: gpui::transparent_black(),
            ink: tokens.bg,
            symbol_paper: Some(tokens.ink),
            expired_opacity: 0.12,
        }
    }
}

#[derive(IntoElement)]
pub struct QrCode {
    modules: Option<QrModules>,
    label: SharedString,
    expired: bool,
    look: QrLook,
}

impl QrCode {
    pub fn new(qr: &PairingQr, look: QrLook) -> Self {
        let modules = qr_path(qr);
        if modules.is_none() {
            eprintln!(
                "pairing qr rejected size={} modules={}",
                qr.size,
                qr.modules.len()
            );
        }
        Self {
            modules,
            label: "Pairing code".into(),
            expired: false,
            look,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub fn expired(mut self, expired: bool) -> Self {
        self.expired = expired;
        self
    }

    pub fn painted(&self) -> Option<&QrModules> {
        self.modules.as_ref()
    }
}

pub fn module_bounds(modules: &QrModules, area: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    let side = modules.side as usize;
    let column = |index: u32| crate::grid::line(area.left(), area.size.width, index as usize, side);
    let line = |index: u32| crate::grid::line(area.top(), area.size.height, index as usize, side);
    modules
        .dark
        .iter()
        .map(|rect| {
            Bounds::from_corners(
                point(column(rect.x), line(rect.y)),
                point(column(rect.x + 1), line(rect.y + 1)),
            )
        })
        .collect()
}

impl RenderOnce for QrCode {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let look = self.look;
        let side = look.side;
        let modules = self.modules;
        div()
            .id("pairing-qr")
            .debug_selector(|| "pairing-qr".into())
            .named(Role::Image, self.label)
            .relative()
            .size(side)
            .flex_none()
            .overflow_hidden()
            .rounded(look.radius)
            .bg(look.paper)
            .when_some(modules, move |frame, modules| {
                let symbol_radius = side * (2. / 29.);
                frame.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            if let Some(paper) = look.symbol_paper {
                                window.paint_quad(fill(bounds, paper).corner_radii(symbol_radius));
                            }
                            for module in module_bounds(&modules, bounds) {
                                window.paint_quad(fill(module, look.ink));
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .when(self.expired, |canvas| canvas.opacity(look.expired_opacity)),
                )
            })
    }
}
