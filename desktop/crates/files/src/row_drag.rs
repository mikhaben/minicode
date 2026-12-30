use std::path::PathBuf;

use gpui::{
    Context, ExternalPaths, IntoElement, ParentElement, Pixels, Point, Render, Styled, Window, div,
    px, relative,
};
use minicode_app_core::machine::Machine;
use minicode_connection::machines::MachineId;
use minicode_theme::{RADIUS_DESKTOP, SHADOW_FLOAT};
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::theme::theme;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const GRAB: Point<Pixels> = Point {
    x: px(12.),
    y: px(13.),
};
const PILL_HEIGHT: f32 = 26.;
const PILL_MAX_WIDTH: f32 = 280.;
const PILL_PAD_LEFT: f32 = 7.;
const PILL_PAD_RIGHT: f32 = 9.;
const PILL_GAP: f32 = 6.;
const PILL_TEXT: TextStep = PX_12;
const PILL_ICON: f32 = 16.;
const PILL_OPACITY: f32 = 0.94;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedFile {
    pub path: String,
    pub name: String,
    pub machine: Machine,
}

impl DraggedFile {
    pub fn local_paths(&self) -> Option<ExternalPaths> {
        (self.machine.id == MachineId::local())
            .then(|| ExternalPaths(vec![PathBuf::from(&self.path)].into()))
    }
}

pub struct FileDragPreview {
    name: String,
    lead: Point<Pixels>,
}

impl FileDragPreview {
    pub fn new(file: &DraggedFile, cursor: Point<Pixels>) -> Self {
        Self {
            name: file.name.clone(),
            lead: Point {
                x: (cursor.x - GRAB.x).max(Pixels::ZERO),
                y: (cursor.y - GRAB.y).max(Pixels::ZERO),
            },
        }
    }
}

impl Render for FileDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        div().pl(self.lead.x).pt(self.lead.y).child(
            div()
                .flex()
                .h(px(PILL_HEIGHT))
                .max_w(px(PILL_MAX_WIDTH))
                .items_center()
                .gap(px(PILL_GAP))
                .pl(px(PILL_PAD_LEFT))
                .pr(px(PILL_PAD_RIGHT))
                .overflow_hidden()
                .rounded(RADIUS_DESKTOP.xs)
                .border_1()
                .border_color(theme.stroke_control)
                .bg(theme.surface_sheet)
                .shadow(vec![SHADOW_FLOAT])
                .opacity(PILL_OPACITY)
                .text_step(PILL_TEXT)
                .line_height(relative(1.))
                .text_color(theme.text)
                .whitespace_nowrap()
                .child(file_type_icon(&self.name, px(PILL_ICON)))
                .child(div().min_w_0().truncate().child(self.name.clone())),
        )
    }
}
