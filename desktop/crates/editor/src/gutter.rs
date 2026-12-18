pub const GUTTER_PADDING_LEFT: f32 = 4.;
pub const LINE_NUMBER_MIN_WIDTH: f32 = 36.;
pub const LINE_NUMBER_PADDING_LEFT: f32 = 4.;
pub const LINE_NUMBER_PADDING_RIGHT: f32 = 8.;
pub const FOLD_GUTTER_WIDTH: f32 = 12.;
pub const FOLD_MARKER_PADDING: f32 = 2.;
pub const GUTTER_BORDER: f32 = 1.;
pub const GIT_GUTTER_WIDTH: f32 = 22.;
pub const GIT_MARKER_WIDTH: f32 = 3.;
pub const FOLD_OPEN: &str = "⌄";
pub const FOLD_CLOSED: &str = "›";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gutter {
    pub git: f32,
    pub numbers: f32,
    pub width: f32,
}

impl Gutter {
    pub fn new(line_count: usize, digit_width: f32, git: bool) -> Self {
        let git = if git { GIT_GUTTER_WIDTH } else { 0. };
        let digits = line_count.max(1).to_string().len() as f32;
        let numbers = (digits * digit_width + LINE_NUMBER_PADDING_LEFT + LINE_NUMBER_PADDING_RIGHT)
            .max(LINE_NUMBER_MIN_WIDTH);
        Self {
            git,
            numbers,
            width: GUTTER_PADDING_LEFT + git + numbers + FOLD_GUTTER_WIDTH + GUTTER_BORDER,
        }
    }

    pub fn number_right(&self) -> f32 {
        GUTTER_PADDING_LEFT + self.git + self.numbers - LINE_NUMBER_PADDING_RIGHT
    }

    pub fn fold_left(&self) -> f32 {
        GUTTER_PADDING_LEFT + self.git + self.numbers
    }

    pub fn git_marker_left(&self) -> f32 {
        GUTTER_PADDING_LEFT + self.git - GIT_MARKER_WIDTH
    }

    pub fn git_center(&self) -> f32 {
        GUTTER_PADDING_LEFT + self.git / 2.
    }

    pub fn fold_marker_left(&self) -> f32 {
        self.fold_left() + FOLD_MARKER_PADDING
    }

    pub fn is_fold_hit(&self, x: f32) -> bool {
        x >= self.fold_left() && x < self.fold_left() + FOLD_GUTTER_WIDTH
    }

    pub fn border_left(&self) -> f32 {
        self.width - GUTTER_BORDER
    }
}
