//! AAC-LC through chelys-aac, a pure-Rust encoder: no system codec is needed.

use crate::{
    Error, Result,
    audio::{AacEncoder, CHANNELS, RATE},
};
use chelys_aac::{Config, Encoder, Framing, Rate};

const BITRATE: u32 = 128_000;

pub fn aac_encoder() -> Result<Box<dyn AacEncoder>> {
    let config = Config::new(RATE, CHANNELS, Rate::Constant { bits_per_second: BITRATE }).framing(Framing::Raw);
    let encoder = Encoder::new(config).map_err(|e| Error::platform("Starting the AAC encoder", e))?;
    Ok(Box::new(Aac(Some(encoder))))
}

/// `finish` consumes the encoder, so it lives in an option.
struct Aac(Option<Encoder>);

impl AacEncoder for Aac {
    fn config(&self) -> (Vec<u8>, u32) {
        let encoder = self.0.as_ref().expect("config is read before finish");
        (encoder.audio_specific_config(), encoder.delay() as u32)
    }

    fn encode(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
        let encoder = self.0.as_mut().ok_or_else(|| Error::platform("Encoding audio", "the encoder is finished"))?;
        encoder
            .encode_interleaved(pcm, &mut |frame: &[u8]| out.push(frame.to_vec()))
            .map_err(|e| Error::platform("Encoding audio", e))
    }

    fn finish(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()> {
        if let Some(encoder) = self.0.take() {
            encoder.finish(&mut |frame: &[u8]| out.push(frame.to_vec()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AAC_FRAME;
    use std::{io::Write, process::Command};

    const CHIRP: usize = 4096;
    const BLOCKS: usize = 48;
    /// The first and the last stretch of the stream are where encoders lose samples.
    const AT: [usize; 2] = [0, BLOCKS * AAC_FRAME - CHIRP];

    fn chirp() -> Vec<f32> {
        (0..CHIRP)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                0.5 * (std::f32::consts::TAU * (500.0 * t + 0.5 * 40_000.0 * t * t)).sin()
            })
            .collect()
    }

    /// Wraps raw AAC-LC 48 kHz stereo packets in ADTS so that ffmpeg can decode them.
    fn adts(packets: &[Vec<u8>]) -> Vec<u8> {
        let mut file = Vec::new();
        for p in packets {
            let n = p.len() + 7;
            file.extend([0xFF, 0xF1, 0x4C, 0x80 | (n >> 11) as u8, (n >> 3) as u8, (n << 5) as u8 | 0x1F, 0xFC]);
            file.extend(p);
        }
        file
    }

    /// Encodes a chirp at the start and one at the end, decodes with ffmpeg, and checks that both
    /// come back intact, exactly `priming` samples late.
    #[test]
    fn priming_is_the_delay_ffmpeg_decodes() {
        let Some(ffmpeg) = ["C:/ffmpeg/bin/ffmpeg.exe", "ffmpeg"]
            .into_iter()
            .find(|f| Command::new(f).arg("-version").output().is_ok())
        else {
            return eprintln!("skipped: no ffmpeg to decode with");
        };
        let mut encoder = aac_encoder().unwrap();
        let (config, priming) = encoder.config();
        assert_eq!(config, [0x11, 0x90], "AAC-LC, 48 kHz, stereo");

        let reference = chirp();
        let mut signal = vec![0.0; BLOCKS * AAC_FRAME * CHANNELS];
        for at in AT {
            for (i, &x) in reference.iter().enumerate() {
                signal[(at + i) * CHANNELS] = x;
            }
        }
        let mut packets = Vec::new();
        for block in signal.chunks(AAC_FRAME * CHANNELS) {
            encoder.encode(block, &mut packets).unwrap();
        }
        encoder.finish(&mut packets).unwrap();
        assert!(packets.len() > BLOCKS && packets.iter().all(|p| p.len() > 1 && p.len() < 1500), "{}", packets.len());

        let path = std::env::temp_dir().join("opr-aac-priming.aac");
        std::fs::File::create(&path).unwrap().write_all(&adts(&packets)).unwrap();
        let decoded =
            Command::new(ffmpeg).args(["-v", "error", "-i"]).arg(&path).args(["-f", "f32le", "-"]).output().unwrap();
        std::fs::remove_file(&path).unwrap();
        let left: Vec<f32> =
            decoded.stdout.as_chunks::<8>().0.iter().map(|f| f32::from_le_bytes([f[0], f[1], f[2], f[3]])).collect();

        let energy: f32 = reference.iter().map(|x| x * x).sum();
        for at in AT {
            let score = |lag: usize| -> f32 { reference.iter().zip(&left[lag..]).map(|(a, b)| a * b).sum() };
            let lag = (at.saturating_sub(100)..at + 3000).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
            assert_eq!(lag - at, priming as usize, "chirp at {at}");
            assert!(score(lag) > 0.9 * energy, "chirp at {at} is damaged: {} of {energy}", score(lag));
        }
    }
}
