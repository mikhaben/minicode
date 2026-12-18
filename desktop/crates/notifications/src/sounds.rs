use std::f32::consts::PI;

use crate::Cue;

pub const SAMPLE_RATE: u32 = 48_000;
pub const VOLUME: f32 = 0.55;
pub const OUTPUT_GAIN: f32 = 4.;
pub const LIMITER_THRESHOLD_DB: f32 = -8.;
const SILENT: f32 = 0.0001;
const STOP_PADDING: f32 = 0.05;
const INAUDIBLE: f32 = 0.001;
const LOWPASS_Q_DB: f32 = 1.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Success,
    Bloom,
    Chime,
    Toggle,
    Scan,
}

impl Cue {
    pub fn sound(self) -> Sound {
        match self {
            Cue::TurnFinished => Sound::Success,
            Cue::InboxUnseen => Sound::Bloom,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Sine { frequency: f32, detune: f32 },
    Bandpass { frequency: f32, q: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Layer {
    source: Source,
    offset: f32,
    attack: f32,
    decay: f32,
    peak: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shimmer {
    delay: f32,
    feedback: f32,
    wet: f32,
    lowpass: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct Recipe {
    master: f32,
    layers: Vec<Layer>,
    shimmer: Option<Shimmer>,
}

const fn tone(frequency: f32, offset: f32, attack: f32, decay: f32, peak: f32) -> Layer {
    Layer {
        source: Source::Sine {
            frequency,
            detune: 0.,
        },
        offset,
        attack,
        decay,
        peak,
    }
}

const fn shimmer(delay: f32, feedback: f32, wet: f32, lowpass: f32) -> Option<Shimmer> {
    Some(Shimmer {
        delay,
        feedback,
        wet,
        lowpass,
    })
}

fn recipe(sound: Sound) -> Recipe {
    match sound {
        Sound::Success => Recipe {
            master: 0.5,
            layers: vec![
                tone(880., 0., 0.004, 0.09, 0.06),
                tone(1108.73, 0.06, 0.004, 0.1, 0.06),
                tone(1318.51, 0.12, 0.004, 0.18, 0.07),
            ],
            shimmer: shimmer(0.1, 0.22, 0.16, 4500.),
        },
        Sound::Bloom => Recipe {
            master: 0.5,
            layers: vec![
                tone(528., 0., 0.06, 0.32, 0.06),
                Layer {
                    source: Source::Sine {
                        frequency: 528.,
                        detune: 12.,
                    },
                    ..tone(528., 0., 0.06, 0.34, 0.05)
                },
            ],
            shimmer: shimmer(0.15, 0.2, 0.12, 2500.),
        },
        Sound::Chime => Recipe {
            master: 0.5,
            layers: vec![
                tone(1046.5, 0., 0.006, 0.22, 0.09),
                tone(1568., 0.09, 0.006, 0.26, 0.08),
            ],
            shimmer: shimmer(0.12, 0.25, 0.18, 4000.),
        },
        Sound::Toggle => Recipe {
            master: 0.4,
            layers: vec![
                Layer {
                    source: Source::Bandpass {
                        frequency: 2200.,
                        q: 1.6,
                    },
                    offset: 0.,
                    attack: 0.001,
                    decay: 0.016,
                    peak: 0.12,
                },
                Layer {
                    source: Source::Bandpass {
                        frequency: 3800.,
                        q: 1.6,
                    },
                    offset: 0.024,
                    attack: 0.001,
                    decay: 0.02,
                    peak: 0.1,
                },
            ],
            shimmer: None,
        },
        Sound::Scan => Recipe {
            master: 0.4,
            layers: vec![
                tone(740., 0., 0.002, 0.055, 0.05),
                tone(1110., 0.045, 0.002, 0.055, 0.045),
                tone(1665., 0.09, 0.002, 0.07, 0.04),
            ],
            shimmer: shimmer(0.065, 0.16, 0.1, 4200.),
        },
    }
}

fn ramp(from: f32, to: f32, progress: f32) -> f32 {
    from * (to / from).powf(progress.clamp(0., 1.))
}

fn envelope(layer: &Layer, t: f32) -> f32 {
    if t < layer.attack {
        ramp(SILENT, layer.peak, t / layer.attack)
    } else {
        ramp(layer.peak, SILENT, (t - layer.attack) / layer.decay)
    }
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    x: [f32; 2],
    y: [f32; 2],
}

impl Biquad {
    fn bandpass(frequency: f32, q: f32) -> Self {
        let w = 2. * PI * frequency / SAMPLE_RATE as f32;
        let alpha = w.sin() / (2. * q);
        Self::normalized([alpha, 0., -alpha], [1. + alpha, -2. * w.cos(), 1. - alpha])
    }

    fn lowpass(frequency: f32) -> Self {
        let w = 2. * PI * frequency / SAMPLE_RATE as f32;
        let q = 10f32.powf(LOWPASS_Q_DB / 20.);
        let alpha = w.sin() / (2. * q);
        let cos = w.cos();
        Self::normalized(
            [(1. - cos) / 2., 1. - cos, (1. - cos) / 2.],
            [1. + alpha, -2. * cos, 1. - alpha],
        )
    }

    fn normalized(b: [f32; 3], a: [f32; 3]) -> Self {
        Self {
            b: b.map(|b| b / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
            ..Self::default()
        }
    }

    fn step(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2. - 1.
    }
}

fn shimmer_tail(shimmer: Option<Shimmer>) -> f32 {
    match shimmer {
        Some(shimmer) if shimmer.feedback > 0. => {
            shimmer.delay * (1. + (INAUDIBLE.ln() / shimmer.feedback.ln()).ceil())
        }
        _ => 0.,
    }
}

pub fn render(sound: Sound, volume: f32) -> Vec<f32> {
    let recipe = recipe(sound);
    let rate = SAMPLE_RATE as f32;
    let end = recipe
        .layers
        .iter()
        .map(|layer| layer.offset + layer.attack + layer.decay + STOP_PADDING)
        .fold(0., f32::max);
    let length = ((end + shimmer_tail(recipe.shimmer)) * rate).ceil() as usize;
    let mut dry = vec![0f32; length];
    let mut noise = Noise(0x9e37_79b9);
    for layer in &recipe.layers {
        let start = (layer.offset * rate) as usize;
        let span = ((layer.attack + layer.decay + STOP_PADDING) * rate) as usize;
        let mut filter = match layer.source {
            Source::Bandpass { frequency, q } => Some(Biquad::bandpass(frequency, q)),
            Source::Sine { .. } => None,
        };
        for index in 0..span.min(length.saturating_sub(start)) {
            let t = index as f32 / rate;
            let wave = match layer.source {
                Source::Sine { frequency, detune } => {
                    let pitch = frequency * 2f32.powf(detune / 1200.);
                    (2. * PI * pitch * t).sin()
                }
                Source::Bandpass { .. } => filter
                    .as_mut()
                    .map_or(0., |filter| filter.step(noise.next())),
            };
            dry[start + index] += wave * envelope(layer, t) * recipe.master * volume;
        }
    }
    let mut out = dry.clone();
    if let Some(shimmer) = recipe.shimmer {
        let delay = ((shimmer.delay * rate) as usize).max(1);
        let mut line = vec![0f32; length + delay];
        let mut lowpass = Biquad::lowpass(shimmer.lowpass);
        for index in 0..length {
            let filtered = lowpass.step(line[index]);
            line[index + delay] = dry[index] + shimmer.feedback * filtered;
            out[index] += shimmer.wet * filtered;
        }
    }
    out.iter().map(|sample| sample * OUTPUT_GAIN).collect()
}

pub fn wav(samples: &[f32]) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX);
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        let pcm = (sample.clamp(-1., 1.) * f32::from(i16::MAX)) as i16;
        bytes.extend_from_slice(&pcm.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sound; 5] = [
        Sound::Success,
        Sound::Bloom,
        Sound::Chime,
        Sound::Toggle,
        Sound::Scan,
    ];

    fn peak(samples: &[f32]) -> f32 {
        samples
            .iter()
            .fold(0., |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn every_cue_stays_under_the_limiter_threshold_the_web_engine_applies() {
        let threshold = 10f32.powf(LIMITER_THRESHOLD_DB / 20.);
        for sound in ALL {
            let samples = render(sound, VOLUME);
            let peak = peak(&samples);
            assert!(peak > 0.01, "{sound:?} is audible: {peak}");
            assert!(peak < threshold, "{sound:?} peaks at {peak}");
        }
    }

    #[test]
    fn success_rises_through_its_three_notes_and_its_echo_outlasts_them() {
        let samples = render(Sound::Success, VOLUME);
        let at = |seconds: f32| (seconds * SAMPLE_RATE as f32) as usize;
        let window = |from: f32, to: f32| peak(&samples[at(from)..at(to)]);
        assert!(window(0.0, 0.02) > 0.05, "the first note starts at once");
        assert!(
            window(0.12, 0.13) > window(0.0, 0.05),
            "the third note is the loudest"
        );
        let notes_end = 0.12 + 0.004 + 0.18 + STOP_PADDING;
        assert!(
            window(notes_end, notes_end + 0.1) > 0.001,
            "the shimmer tail"
        );
        assert!(samples.len() as f32 / SAMPLE_RATE as f32 > notes_end + 0.3);
    }

    #[test]
    fn a_wav_carries_its_header_and_sixteen_bit_samples() {
        let bytes = wav(&[0., 1., -1.]);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(bytes.len(), 44 + 6);
        assert_eq!(i16::from_le_bytes([bytes[46], bytes[47]]), i16::MAX);
    }
}
