use std::io::Cursor;

use rodio::{Decoder, DeviceSinkBuilder, Player};

fn decode(bytes: &[u8]) -> Result<Decoder<Cursor<Vec<u8>>>, String> {
    Decoder::try_from(Cursor::new(bytes.to_vec()))
        .map_err(|error| format!("Linux could not read the sound cue: {error}"))
}

pub(crate) fn play_wav(bytes: &[u8]) -> Result<(), String> {
    let source = decode(bytes)?;
    let mut output = DeviceSinkBuilder::open_default_sink()
        .map_err(|error| format!("Linux could not open an audio output device: {error}"))?;
    output.log_on_drop(false);
    let player = Player::connect_new(output.mixer());
    player.append(source);
    std::thread::Builder::new()
        .name("notification-sound".into())
        .spawn(move || {
            player.sleep_until_end();
            drop(output);
        })
        .map_err(|error| format!("Linux could not start sound playback: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use rodio::Source;

    use super::decode;

    #[test]
    fn linux_decodes_sixteen_bit_mono_cues_without_opening_an_audio_device() {
        let samples = [0i16, i16::MAX, 0, i16::MIN];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&44u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&48_000u32.to_le_bytes());
        bytes.extend_from_slice(&96_000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&8u32.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let source = decode(&bytes).expect("a PCM WAV cue");
        assert_eq!(source.channels().get(), 1);
        assert_eq!(source.sample_rate().get(), 48_000);
        let decoded: Vec<f32> = source.collect();
        assert_eq!(decoded.len(), 4);
        assert_eq!(decoded[0], 0.);
        assert!(decoded[1] > 0.99);
        assert_eq!(decoded[2], 0.);
        assert_eq!(decoded[3], -1.);
        assert!(decode(b"not a sound").is_err());
    }
}
