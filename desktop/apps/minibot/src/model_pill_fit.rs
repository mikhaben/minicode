use gpui::{Pixels, px};

pub(crate) const PAD_LEFT: f32 = 16.;
pub(crate) const PAD_RIGHT: f32 = 12.;
pub(crate) const GAP: f32 = 8.;
pub(crate) const MARK: f32 = 18.;
pub(crate) const NAME_MAX: f32 = 160.;
pub(crate) const NAME_MIN: f32 = 56.;
pub(crate) const BOLT: f32 = 13.;
pub(crate) const CHEVRON: f32 = 14.;
pub(crate) const HANG_EDGE: f32 = 16.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PillFit {
    Hang,
    Inline { name: Option<Pixels>, effort: bool },
}

impl PillFit {
    pub const WHOLE: Self = Self::Inline {
        name: Some(px(NAME_MAX)),
        effort: true,
    };

    pub fn name(self) -> Option<Pixels> {
        match self {
            Self::Hang => Some(px(NAME_MAX)),
            Self::Inline { name, .. } => name,
        }
    }

    pub fn effort(self) -> bool {
        match self {
            Self::Hang => true,
            Self::Inline { effort, .. } => effort,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillWidths {
    pub name: Pixels,
    pub effort: Option<Pixels>,
    pub fast: bool,
}

impl PillWidths {
    fn bare(&self) -> Pixels {
        px(PAD_LEFT + MARK + GAP + CHEVRON + PAD_RIGHT)
    }

    fn tail(&self) -> Pixels {
        let effort = self.effort.map_or(Pixels::ZERO, |effort| effort + px(GAP));
        let bolt = if self.fast {
            px(BOLT + GAP)
        } else {
            Pixels::ZERO
        };
        effort + bolt
    }

    fn name(&self) -> Pixels {
        self.name.min(px(NAME_MAX))
    }

    pub fn whole(&self) -> Pixels {
        self.bare() + px(GAP) + self.name() + self.tail()
    }
}

pub fn pill_fit(widths: &PillWidths, room: Pixels, budget: Pixels, gap: Pixels) -> PillFit {
    if room >= widths.whole() + gap + px(HANG_EDGE) {
        return PillFit::Hang;
    }
    if budget >= widths.whole() {
        return PillFit::WHOLE;
    }
    let with_effort = budget - widths.bare() - px(GAP) - widths.tail();
    if with_effort >= px(NAME_MIN) {
        return PillFit::Inline {
            name: Some(with_effort),
            effort: true,
        };
    }
    let without_effort = budget - widths.bare() - px(GAP);
    if without_effort >= px(NAME_MIN) {
        return PillFit::Inline {
            name: Some(without_effort),
            effort: false,
        };
    }
    PillFit::Inline {
        name: None,
        effort: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTHS: PillWidths = PillWidths {
        name: px(70.),
        effort: Some(px(32.)),
        fast: true,
    };

    #[test]
    fn a_wide_gutter_hangs_the_whole_pill_outside_the_message_pill() {
        let whole = WIDTHS.whole();
        assert_eq!(
            pill_fit(&WIDTHS, whole + px(8. + HANG_EDGE), px(10.), px(8.)),
            PillFit::Hang
        );
        assert_eq!(
            pill_fit(&WIDTHS, whole, px(1000.), px(8.)),
            PillFit::WHOLE,
            "a gutter one gap short keeps the pill inline"
        );
    }

    #[test]
    fn a_narrow_column_truncates_the_name_then_drops_effort_then_the_name() {
        let whole = WIDTHS.whole();
        let truncated = pill_fit(&WIDTHS, Pixels::ZERO, whole - px(10.), px(8.));
        assert_eq!(
            truncated,
            PillFit::Inline {
                name: Some(px(60.)),
                effort: true
            }
        );
        let no_effort = pill_fit(&WIDTHS, Pixels::ZERO, whole - px(30.), px(8.));
        assert!(!no_effort.effort());
        assert!(no_effort.name().is_some_and(|name| name >= px(NAME_MIN)));
        let bare = pill_fit(&WIDTHS, Pixels::ZERO, px(70.), px(8.));
        assert_eq!(bare.name(), None);
        assert!(!bare.effort());
    }
}
