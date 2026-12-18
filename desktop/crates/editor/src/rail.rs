pub const RAIL_WIDTH: f32 = 18.;
pub const MIN_THUMB: f32 = 32.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub scrollable: bool,
    pub max_scroll: f32,
    pub max_thumb_top: f32,
    pub thumb_height: f32,
    pub thumb_top: f32,
}

impl Metrics {
    pub fn new(scroll: f32, content: f32, viewport: f32, track: f32) -> Self {
        let viewport = viewport.max(0.);
        let content = content.max(viewport);
        let track = track.max(0.);
        let max_scroll = (content - viewport).max(0.);
        if track == 0. || max_scroll == 0. {
            return Self {
                scrollable: false,
                max_scroll,
                max_thumb_top: 0.,
                thumb_height: track,
                thumb_top: 0.,
            };
        }
        let thumb_height = (track * viewport / content).max(MIN_THUMB).min(track);
        let max_thumb_top = (track - thumb_height).max(0.);
        Self {
            scrollable: true,
            max_scroll,
            max_thumb_top,
            thumb_height,
            thumb_top: (scroll / max_scroll).clamp(0., 1.) * max_thumb_top,
        }
    }

    pub fn scroll_from_pointer(self, y: f32, drag_offset: f32) -> f32 {
        if self.max_thumb_top == 0. {
            return 0.;
        }
        ((y - drag_offset) / self.max_thumb_top).clamp(0., 1.) * self.max_scroll
    }
}

pub fn line_fraction(line: usize, line_count: usize) -> f32 {
    line as f32 / line_count.max(1) as f32
}
