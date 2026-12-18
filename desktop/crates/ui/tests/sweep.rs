use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AvailableSpace, Context, IntoElement, ParentElement, Render, Styled, StyledText,
    TestAppContext, Window, canvas, div, px, size,
};
use minicode_ui::sweep::{Band, SHEEN_AT_REST, WAVE_AT_REST, band_basis, glint_high, sweep};

const TEXT: &str = "Reading the session notes · café 漢字";

type Measured = Rc<RefCell<Option<(gpui::Size<gpui::Pixels>, gpui::Size<gpui::Pixels>)>>>;

struct Preview {
    band: Band,
    measured: Measured,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let band = self.band;
        let measured = self.measured.clone();
        div().text_size(px(14.)).truncate().child(
            canvas(
                move |_, window, cx| {
                    let available = size(
                        AvailableSpace::Definite(px(160.)),
                        AvailableSpace::MinContent,
                    );
                    let swept = sweep(TEXT, gpui::black(), gpui::white(), band)
                        .into_any_element()
                        .layout_as_root(available, window, cx);
                    let plain = StyledText::new(TEXT)
                        .into_any_element()
                        .layout_as_root(available, window, cx);
                    *measured.borrow_mut() = Some((swept, plain));
                },
                |_, _, _, _| {},
            )
            .w_full()
            .h(px(20.)),
        )
    }
}

mod sweep {
    use super::*;

    #[test]
    fn a_wave_at_rest_sits_past_the_right_edge_as_css_background_position_zero_does() {
        let band = Band::Wave {
            center: WAVE_AT_REST,
            spread: px(20.),
        };
        assert_eq!(band.weight(100., 100.), 0.);
        assert_eq!(band.weight(125., 100.), 1.);
        assert_eq!(Band::wave(0., px(20.)).weight(-25., 100.), 1.);
        assert_eq!(Band::wave(1., px(20.)).weight(125., 100.), 1.);
    }

    #[test]
    fn a_sheen_at_rest_peaks_at_the_right_edge_and_fades_over_two_fifths() {
        let band = Band::Sheen {
            peak: SHEEN_AT_REST,
        };
        assert_eq!(band.weight(100., 100.), 1.);
        assert!((band.weight(80., 100.) - 0.5).abs() < 1e-6);
        assert_eq!(band.weight(60., 100.), 0.);
        assert_eq!(Band::sheen(0.).weight(0., 100.), 1.);
        assert_eq!(Band::sheen(0.5).weight(100., 100.), 1.);
    }

    #[test]
    fn a_glint_crosses_like_a_three_widths_css_gradient_from_background_position_100_to_0() {
        assert_eq!(
            Band::glint(0.).weight(0., 100.),
            0.,
            "it starts left of the text"
        );
        assert_eq!(Band::glint(0.5).weight(50., 100.), 1.);
        assert!((Band::glint(0.5).weight(65., 100.) - 0.5).abs() < 1e-6);
        assert_eq!(Band::glint(0.5).weight(85., 100.), 0.);
        assert_eq!(
            Band::glint(1.).weight(100., 100.),
            0.,
            "it ends right of the text"
        );
    }

    #[test]
    fn a_band_crosses_the_text_itself_not_the_row_it_stretches_across() {
        assert_eq!(
            band_basis(70., 400.),
            70.,
            "a short title in a wide row sweeps at its own pace"
        );
        assert_eq!(
            band_basis(500., 160.),
            160.,
            "a truncated line sweeps what shows"
        );
        assert_eq!(band_basis(0., 0.), 1.);
    }

    #[test]
    fn a_glint_peaks_a_quarter_ink_three_quarters_white_as_color_mix_does() {
        let high = glint_high(gpui::black()).to_rgb();
        for channel in [high.r, high.g, high.b] {
            assert!((channel - 0.75).abs() < 1e-3, "{channel}");
        }
    }

    #[gpui::test]
    fn a_sweep_measures_like_the_plain_text_it_colours(cx: &mut TestAppContext) {
        for band in [Band::sheen(0.3), Band::wave(0.7, px(40.)), Band::glint(0.4)] {
            let measured = Rc::new(RefCell::new(None));
            let (_, cx) = cx.add_window_view(|_, _| Preview {
                band,
                measured: measured.clone(),
            });
            cx.run_until_parked();
            let (swept, plain) = measured.borrow().expect("both texts were measured");
            assert_eq!(swept, plain);
        }
    }
}
