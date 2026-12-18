use std::cell::RefCell;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSSound;
use objc2_foundation::NSData;

thread_local! {
    static PLAYING: RefCell<Vec<Retained<NSSound>>> = const { RefCell::new(Vec::new()) };
}

fn decode(bytes: &[u8]) -> Option<Retained<NSSound>> {
    NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(bytes))
}

pub(crate) fn play_wav(bytes: &[u8]) -> Result<(), String> {
    let sound = decode(bytes).ok_or("macOS could not read the sound cue")?;
    if !sound.play() {
        return Err("macOS refused to play the sound cue".into());
    }
    PLAYING.with_borrow_mut(|playing| {
        playing.retain(|sound| sound.isPlaying());
        playing.push(sound);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::decode;

    fn mono_pcm(samples: u32) -> Vec<u8> {
        let data = samples * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&48_000u32.to_le_bytes());
        bytes.extend_from_slice(&96_000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        bytes.resize(bytes.len() + data as usize, 0);
        bytes
    }

    #[test]
    fn macos_reads_sixteen_bit_mono_wav_and_refuses_garbage() {
        let sound = decode(&mono_pcm(4_800)).expect("a decodable cue");
        assert!(sound.duration() > 0.09 && sound.duration() < 0.11);
        assert!(decode(b"not a sound").is_none());
    }
}
