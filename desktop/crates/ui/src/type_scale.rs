use gpui::{Pixels, Styled, px, relative};

pub const ROOT_LEADING: f32 = 1.5;
pub const LABEL_LEADING: f32 = 1.4;

pub const LEADING_NONE: f32 = 1.;
pub const LEADING_TIGHT: f32 = 1.25;
pub const LEADING_SNUG: f32 = 1.375;
pub const LEADING_NORMAL: f32 = 1.5;
pub const LEADING_RELAXED: f32 = 1.625;
pub const INTER_NORMAL_LEADING: f32 = (1984. + 494.) / 2048.;

pub const TRACKING_TIGHT: f32 = -0.025;
pub const TRACKING_WIDE: f32 = 0.025;
pub const TRACKING_WIDER: f32 = 0.05;
pub const TRACKING_WIDEST: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStep {
    size: f32,
    leading: Option<f32>,
}

impl TextStep {
    const fn arbitrary(size: f32) -> Self {
        Self {
            size,
            leading: None,
        }
    }

    const fn tailwind(size: f32, line_height: f32) -> Self {
        Self {
            size,
            leading: Some(line_height / size),
        }
    }

    pub const fn size(self) -> f32 {
        self.size
    }

    pub const fn leading(self) -> Option<f32> {
        self.leading
    }

    pub const fn with_leading(self, leading: f32) -> Self {
        Self {
            size: self.size,
            leading: Some(leading),
        }
    }

    pub const fn em(self, ratio: f32) -> Self {
        Self {
            size: self.size * ratio,
            leading: self.leading,
        }
    }

    pub const fn sized(self, size: TextStep) -> Self {
        Self {
            size: size.size,
            leading: self.leading,
        }
    }

    pub const fn px(self) -> Pixels {
        px(self.size)
    }

    pub fn line_height(self, inherited: f32) -> Pixels {
        px(self.size * self.leading.unwrap_or(inherited))
    }

    pub fn tracking(self, em: f32) -> Pixels {
        px(self.size * em)
    }
}

pub const PX_8: TextStep = TextStep::arbitrary(8.);
pub const PX_9: TextStep = TextStep::arbitrary(9.);
pub const PX_10: TextStep = TextStep::arbitrary(10.);
pub const PX_10_5: TextStep = TextStep::arbitrary(10.5);
pub const PX_11: TextStep = TextStep::arbitrary(11.);
pub const PX_11_5: TextStep = TextStep::arbitrary(11.5);
pub const PX_12: TextStep = TextStep::arbitrary(12.);
pub const PX_12_5: TextStep = TextStep::arbitrary(12.5);
pub const PX_13: TextStep = TextStep::arbitrary(13.);
pub const PX_13_5: TextStep = TextStep::arbitrary(13.5);
pub const PX_14: TextStep = TextStep::arbitrary(14.);
pub const PX_15: TextStep = TextStep::arbitrary(15.);
pub const PX_16: TextStep = TextStep::arbitrary(16.);
pub const PX_17: TextStep = TextStep::arbitrary(17.);
pub const PX_18: TextStep = TextStep::arbitrary(18.);
pub const PX_19: TextStep = TextStep::arbitrary(19.);
pub const PX_20: TextStep = TextStep::arbitrary(20.);
pub const PX_22: TextStep = TextStep::arbitrary(22.);
pub const PX_24: TextStep = TextStep::arbitrary(24.);
pub const PX_30: TextStep = TextStep::arbitrary(30.);
pub const PX_32: TextStep = TextStep::arbitrary(32.);
pub const PX_44: TextStep = TextStep::arbitrary(44.);
pub const PX_46: TextStep = TextStep::arbitrary(46.);
pub const PX_52: TextStep = TextStep::arbitrary(52.);

pub const XS: TextStep = TextStep::tailwind(12., 16.);
pub const SM: TextStep = TextStep::tailwind(14., 20.);
pub const BASE: TextStep = TextStep::tailwind(16., 24.);
pub const LG: TextStep = TextStep::tailwind(18., 28.);
pub const XL: TextStep = TextStep::tailwind(20., 28.);
pub const XL_2: TextStep = TextStep::tailwind(24., 32.);
pub const XL_3: TextStep = TextStep::tailwind(30., 36.);

pub trait TypeScaled: Styled + Sized {
    fn text_step(self, step: TextStep) -> Self {
        let sized = self.text_size(step.px());
        match step.leading {
            Some(leading) => sized.line_height(relative(leading)),
            None => sized,
        }
    }

    fn root_type(self) -> Self {
        self.line_height(relative(ROOT_LEADING))
    }
}

impl<T: Styled> TypeScaled for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailwind_steps_carry_tailwinds_line_heights() {
        for (step, size, line) in [
            (XS, 12., 16.),
            (SM, 14., 20.),
            (BASE, 16., 24.),
            (LG, 18., 28.),
            (XL, 20., 28.),
            (XL_2, 24., 32.),
            (XL_3, 30., 36.),
        ] {
            assert_eq!(step.size(), size);
            assert!(
                (f32::from(step.line_height(ROOT_LEADING)) - line).abs() < 1e-4,
                "{size}px leads {:?}, not {line}",
                step.line_height(ROOT_LEADING)
            );
        }
    }

    #[test]
    fn an_arbitrary_size_inherits_its_line_height_as_text_px_does() {
        assert_eq!(PX_12.leading(), None);
        assert_eq!(PX_12.line_height(ROOT_LEADING), px(18.));
        assert_eq!(
            PX_12.line_height(XS.leading().expect("text-xs sets a line height")),
            px(16.)
        );
        assert_eq!(
            PX_10.with_leading(LABEL_LEADING).line_height(ROOT_LEADING),
            px(14.)
        );
    }

    #[test]
    fn tracking_converts_em_from_the_steps_own_size() {
        assert_eq!(PX_10.tracking(TRACKING_WIDEST), px(1.));
        assert_eq!(PX_20.tracking(TRACKING_TIGHT), px(-0.5));
    }
}
