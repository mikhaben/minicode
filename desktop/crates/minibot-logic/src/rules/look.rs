use minicode_protocol::minibot::MinibotTone;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tone {
    pub id: MinibotTone,
    pub name: &'static str,
    pub detail: &'static str,
    pub sample: &'static str,
}

pub const TONES: [Tone; 3] = [
    Tone {
        id: MinibotTone::Brief,
        name: "Brief",
        detail: "Short, direct replies.",
        sample: "Build’s green. 11 minutes, upload skipped.",
    },
    Tone {
        id: MinibotTone::Warm,
        name: "Warm",
        detail: "Friendly replies with the important details.",
        sample: "Good news: the build is green. It took 11 minutes, and I skipped the upload like you asked.",
    },
    Tone {
        id: MinibotTone::Thorough,
        name: "Thorough",
        detail: "Detailed replies that explain the work and its outcome.",
        sample: "Green after 11 minutes. Notarization took 9 of them, so the 30-minute limit has room. Upload skipped.",
    },
];

pub const FACE_COLOR_NAMES: [&str; 5] = ["Mint", "Lime", "Sky", "Coral", "Pearl"];

pub fn chosen_tone(tone: MinibotTone) -> MinibotTone {
    match tone {
        MinibotTone::Unknown => MinibotTone::Warm,
        known => known,
    }
}
