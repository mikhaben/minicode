use std::panic::{AssertUnwindSafe, catch_unwind};

use mermaid_rs_renderer::{LayoutConfig, RenderOptions, Theme, render_strict};

use crate::CodeFence;

pub const DIAGRAM_FILE_NAME: &str = "diagram.mmd";
const DIAGRAM_TEXT: f32 = 13.;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiagramLook {
    pub font: String,
    pub text: String,
    pub muted: String,
    pub surface: String,
    pub outline: String,
    pub line: String,
    pub lifeline: String,
    pub group: String,
    pub group_line: String,
    pub note: String,
    pub note_line: String,
    pub activation: String,
    pub series: [String; 7],
}

pub fn is_mermaid(language: &str) -> bool {
    language.eq_ignore_ascii_case("mermaid")
}

fn quiet(look: &DiagramLook) -> Theme {
    let pick = |index: usize| look.series[index % look.series.len()].clone();
    Theme {
        font_family: look.font.clone(),
        font_size: DIAGRAM_TEXT,
        primary_color: look.surface.clone(),
        primary_text_color: look.text.clone(),
        primary_border_color: look.outline.clone(),
        line_color: look.line.clone(),
        secondary_color: look.surface.clone(),
        tertiary_color: look.surface.clone(),
        edge_label_background: look.surface.clone(),
        cluster_background: look.group.clone(),
        cluster_border: look.group_line.clone(),
        background: look.surface.clone(),
        sequence_actor_fill: look.surface.clone(),
        sequence_actor_border: look.outline.clone(),
        sequence_actor_line: look.lifeline.clone(),
        sequence_note_fill: look.note.clone(),
        sequence_note_border: look.note_line.clone(),
        sequence_activation_fill: look.activation.clone(),
        sequence_activation_border: look.outline.clone(),
        text_color: look.muted.clone(),
        git_colors: std::array::from_fn(pick),
        git_inv_colors: std::array::from_fn(|_| look.surface.clone()),
        git_branch_label_colors: std::array::from_fn(|_| look.surface.clone()),
        git_commit_label_color: look.muted.clone(),
        git_commit_label_background: look.surface.clone(),
        git_tag_label_color: look.text.clone(),
        git_tag_label_background: look.surface.clone(),
        git_tag_label_border: look.outline.clone(),
        pie_colors: std::array::from_fn(pick),
        pie_title_text_color: look.text.clone(),
        pie_section_text_color: look.surface.clone(),
        pie_legend_text_color: look.muted.clone(),
        pie_stroke_color: look.surface.clone(),
        pie_outer_stroke_color: look.outline.clone(),
        ..Theme::dark()
    }
}

pub fn mermaid_svg(code: &str, look: &DiagramLook) -> Result<String, String> {
    let options = RenderOptions {
        theme: quiet(look),
        layout: LayoutConfig::default(),
    };
    match catch_unwind(AssertUnwindSafe(|| render_strict(code, options))) {
        Ok(Ok(svg)) => Ok(svg),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("the diagram renderer stopped on this diagram".to_owned()),
    }
}

pub fn diagram_code_fence(fence: CodeFence) -> CodeFence {
    if !is_mermaid(&fence.language) {
        return fence;
    }
    CodeFence {
        file_name: Some(DIAGRAM_FILE_NAME.to_owned()),
        line_numbers: false,
        ..fence
    }
}
