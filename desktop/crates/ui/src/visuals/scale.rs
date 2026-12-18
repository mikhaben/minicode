#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    pub max: f64,
    pub ticks: Vec<f64>,
}

const TICKS_AIMED: f64 = 4.;
const NICE_STEPS: [f64; 5] = [1., 2., 2.5, 5., 10.];

pub fn nice_scale(top: f64) -> Scale {
    if !top.is_finite() || top <= 0. {
        return Scale {
            max: TICKS_AIMED,
            ticks: (0..=4).map(f64::from).collect(),
        };
    }
    let raw = top / TICKS_AIMED;
    let power = 10f64.powf(raw.log10().floor());
    let step = NICE_STEPS
        .into_iter()
        .find(|nice| raw / power <= *nice)
        .unwrap_or(10.)
        * power;
    let (step, count, max) = if step.is_finite() && step > 0. {
        let count = ((top / step - 1e-9).ceil() as usize).clamp(1, 5);
        let max = count as f64 * step;
        if max.is_finite() {
            (step, count, max)
        } else {
            (raw, TICKS_AIMED as usize, top)
        }
    } else {
        (raw, TICKS_AIMED as usize, top)
    };
    Scale {
        max,
        ticks: (0..=count)
            .map(|index| {
                let value = if index == count {
                    max
                } else {
                    index as f64 * step
                };
                if value.abs() < 1e9 {
                    (value * 1e6).round() / 1e6
                } else {
                    value
                }
            })
            .collect(),
    }
}

pub fn label_every(count: usize, width: f32, room: f32) -> usize {
    if count == 0 || width <= 0. {
        return 1;
    }
    let fits = (width / room).floor().max(1.) as usize;
    count.div_ceil(fits).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_land_on_one_two_or_five_steps_above_the_data() {
        assert_eq!(nice_scale(14.2).ticks, [0., 5., 10., 15.]);
        assert_eq!(nice_scale(8.3).max, 10.);
        assert_eq!(nice_scale(2050.).ticks, [0., 1000., 2000., 3000.]);
        assert_eq!(nice_scale(0.).max, 4.);
        assert_eq!(nice_scale(f64::NAN).ticks.len(), 5);
        for extreme in [1.7e308, f64::MAX] {
            let scale = nice_scale(extreme);
            assert!(scale.max.is_finite() && scale.max >= extreme);
            assert!(scale.ticks.len() <= 6);
            assert!(scale.ticks.iter().all(|tick| tick.is_finite()));
        }
    }

    #[test]
    fn crowded_axes_label_every_nth_point() {
        assert_eq!(label_every(14, 660., 64.), 2);
        assert_eq!(label_every(350, 660., 64.), 35);
        assert_eq!(label_every(5, 660., 64.), 1);
    }
}
