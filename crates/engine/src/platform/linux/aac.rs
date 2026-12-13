//! AAC-LC through chelys-aac, a pure-Rust encoder: no system codec is needed.

use crate::{
    Error, Result,
    audio::{AacEncoder, CHANNELS, RATE, bitrate},
    platform::Quality,
};
use chelys_aac::{Config, Encoder, Framing, Rate};

pub fn aac_encoder(quality: Quality) -> Result<Box<dyn AacEncoder>> {
    let config =
        Config::new(RATE, CHANNELS, Rate::Constant { bits_per_second: bitrate(quality) }).framing(Framing::Raw);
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

    #[test]
    fn sound_survives_the_encoder() {
        crate::audio::tests::check_encoder(aac_encoder(Quality::Automatic).unwrap());
    }
}
