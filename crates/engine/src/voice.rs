//! Brings a voice to one level, whatever the microphone delivers: a laptop's microphone is often 20 dB too quiet, and a
//! headset close to the mouth too loud. The correction follows the loudness of the speech from phrase to phrase, so it
//! changes the volume, not the way somebody speaks, and it does not lift a silent room.

use crate::{
    Result,
    audio::{AudioInput, CHANNELS, RATE},
};
use std::sync::{Arc, Mutex, PoisonError};

/// The loudness speech is brought to, dB of full scale (mean power). With its peaks 15 dB higher it stays just below the
/// limiter, and it lies where video sites put speech.
const TARGET: f32 = -20.0;
/// The most that is added and taken away, dB.
const MOST: f32 = 24.0;
const LEAST: f32 = -10.0;
/// The noise of the room is not lifted above this, dB.
const QUIET: f32 = -50.0;
/// Speech is this much louder than the room, dB, and never below `FAINTEST`.
const ABOVE: f32 = 10.0;
const FAINTEST: f32 = -65.0;
/// Below this no microphone is on, dB.
const SILENCE: f32 = -95.0;
/// Seconds that count as one moment: longer than a syllable, shorter than a phrase.
const MOMENT: f32 = 0.2;
/// Seconds of speech that the level is an average of, those when it rises, and those needed for a first judgement.
const MEMORY: f32 = 1.0;
const RISE: f32 = 0.3;
const FIRST: f32 = 0.25;
/// How fast the correction changes, dB per second.
const UP: f32 = 12.0;
const DOWN: f32 = 30.0;
/// Peaks are kept below this, so that the limiter behind it has next to nothing to do.
const PEAK: f32 = 0.9;
/// Frames that are judged together (10 ms), and those in which a sudden peak is brought down (1 ms).
const STEP: usize = RATE as usize / 100;
const ATTACK: usize = RATE as usize / 1000;

fn power(db: f32) -> f32 {
    10f32.powf(db / 10.0)
}

fn db(power: f32) -> f32 {
    10.0 * power.max(1e-12).log10()
}

/// What is known about a voice at a microphone. Shared, so that what the level meter heard before a recording gives its
/// first word the right volume.
#[derive(Debug)]
pub struct Voice {
    /// Power of this moment.
    moment: f32,
    /// Level of the speech, dB, and the seconds it is taken from (at most `MEMORY`). An average of dB, not of power: there a
    /// loud word outweighs a hundred quiet ones, and the phrase after it would stay as quiet as it is.
    speech: f32,
    heard: f32,
    /// The least power of this second so far and of the one before: speech has gaps, the noise of a room has none.
    least: [f32; 2],
    /// Seconds into this second.
    second: f32,
    /// Power of the room as far as the correction heeds it: up slowly, so that a long note does not count as one.
    room: f32,
    /// The correction now, dB.
    gain: f32,
    /// The factor at the end of the last block.
    last: f32,
}

pub type SharedVoice = Arc<Mutex<Voice>>;

impl Default for Voice {
    fn default() -> Self {
        Self {
            moment: 0.0,
            speech: 0.0,
            heard: 0.0,
            least: [f32::MAX; 2],
            second: 0.0,
            room: f32::MAX,
            gain: 0.0,
            last: 1.0,
        }
    }
}

impl Voice {
    fn learn(&mut self, block: &[f32], seconds: f32) {
        let now = block.iter().map(|x| x * x).sum::<f32>() / block.len() as f32;
        if now < power(SILENCE) {
            return; // a microphone that is switched off says nothing about the room
        }
        self.second += seconds;
        if self.second >= 1.0 {
            (self.second, self.least) = (0.0, [f32::MAX, self.least[0]]);
        }
        self.least[0] = self.least[0].min(now);
        let quietest = self.least[0].min(self.least[1]);
        self.room = quietest.min(self.room * power(2.0 * seconds));
        self.moment += (now - self.moment) * (seconds / MOMENT);
        if now > power(FAINTEST).max(quietest * power(ABOVE)) {
            self.heard = (self.heard + seconds).min(MEMORY);
            let off = db(self.moment) - self.speech;
            self.speech += off * (seconds / if off > 0.0 { self.heard.min(RISE) } else { self.heard });
        }
    }

    /// The correction that this voice needs, dB.
    fn wanted(&self) -> f32 {
        if self.heard < FIRST {
            return self.gain;
        }
        let gain = (TARGET - self.speech).clamp(LEAST, MOST);
        gain.min((QUIET - db(self.room)).max(0.0))
    }

    /// Corrects interleaved samples in place.
    pub fn level(&mut self, samples: &mut [f32]) {
        for block in samples.chunks_mut(STEP * CHANNELS) {
            let frames = (block.len() / CHANNELS).max(1);
            let seconds = frames as f32 / RATE as f32;
            self.learn(block, seconds);
            self.gain += (self.wanted() - self.gain).clamp(-DOWN * seconds, UP * seconds);
            let peak = block.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
            let factor = power(self.gain).sqrt().min(PEAK / peak.max(1e-6)).max(power(LEAST).sqrt());
            let steps = if factor < self.last { frames.min(ATTACK) } else { frames };
            for (i, frame) in block.chunks_mut(CHANNELS).enumerate() {
                let now = self.last + (factor - self.last) * ((i + 1) as f32 / steps as f32).min(1.0);
                frame.iter_mut().for_each(|x| *x *= now);
            }
            self.last = factor;
        }
    }
}

/// A microphone whose voice is brought to one level.
pub struct Leveled {
    input: Box<dyn AudioInput>,
    voice: SharedVoice,
    block: Vec<f32>,
}

impl Leveled {
    pub fn new(input: Box<dyn AudioInput>, voice: SharedVoice) -> Self {
        Self { input, voice, block: Vec::new() }
    }
}

impl AudioInput for Leveled {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        let mut voice = self.voice.lock().unwrap_or_else(PoisonError::into_inner);
        self.input.read(&mut |at, samples| {
            self.block.clear();
            self.block.extend(samples.iter().map(|x| if x.is_finite() { *x } else { 0.0 }));
            voice.level(&mut self.block);
            lend(at, &self.block);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something like speech, `level` dB loud: syllables of noise, four a second, with a pause every two seconds, in a
    /// room with noise of `room` dB.
    fn talk(seconds: usize, level: f32, room: f32) -> Vec<f32> {
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 23) as f32 - 1.0
        };
        let loud = |db: f32| power(db).sqrt() * 3f32.sqrt();
        (0..seconds * RATE as usize)
            .flat_map(|i| {
                let t = i as f32 / RATE as f32;
                let says = t % 2.0 < 1.4 && t % 0.25 < 0.17;
                let x = noise() * loud(room) + if says { noise() * loud(level) } else { 0.0 };
                [x; CHANNELS]
            })
            .collect()
    }

    /// dB of the syllables and of the pauses in the last `seconds`.
    fn heard(sound: &[f32], seconds: usize) -> (f32, f32) {
        let (mut says, mut rests) = (vec![], vec![]);
        let from = sound.len() / CHANNELS - seconds * RATE as usize;
        for (i, frame) in sound.chunks(CHANNELS).enumerate().skip(from) {
            let t = i as f32 / RATE as f32;
            if t % 2.0 < 1.4 && (0.02..0.15).contains(&(t % 0.25)) {
                says.push(frame[0] * frame[0]);
            } else if t % 2.0 > 1.5 {
                rests.push(frame[0] * frame[0]);
            }
        }
        let mean = |v: Vec<f32>| db(v.iter().sum::<f32>() / v.len() as f32);
        (mean(says), mean(rests))
    }

    #[test]
    fn quiet_and_loud_voices_come_out_alike_and_never_clip() {
        for level in [-42.0, -35.0, -25.0, -12.0] {
            let mut sound = talk(12, level, -72.0);
            Voice::default().level(&mut sound);
            let (says, rests) = heard(&sound, 4);
            assert!((says - TARGET).abs() < 3.0, "{level} dB comes out at {says} dB");
            assert!(rests < QUIET + 2.0, "the room is at {rests} dB");
            assert!(sound.iter().all(|x| x.abs() <= 1.0));
        }
    }

    #[test]
    fn a_room_without_a_voice_is_not_lifted() {
        for room in [-80.0, -55.0, -40.0] {
            let quiet = talk(10, -120.0, room);
            let mut sound = quiet.clone();
            Voice::default().level(&mut sound);
            assert!((heard(&sound, 4).1 - room).abs() < 1.5, "{room}: {:?}", heard(&sound, 4));
        }
        let mut nothing = vec![0.0; 9600];
        Voice::default().level(&mut nothing);
        assert!(nothing.iter().all(|x| *x == 0.0));
    }

    #[test]
    fn what_was_heard_before_a_recording_counts_from_its_first_word() {
        let mut voice = Voice::default();
        voice.level(&mut talk(6, -40.0, -75.0));
        let mut first = talk(1, -40.0, -75.0);
        voice.level(&mut first);
        assert!((heard(&first, 1).0 - TARGET).abs() < 3.0, "{:?}", heard(&first, 1));
    }

    /// The loud words once ruled the average for many seconds: the quiet ones after them came out 6 dB lower than without
    /// any correction.
    #[test]
    fn a_quiet_phrase_after_a_loud_one_is_lifted() {
        let mut voice = Voice::default();
        voice.level(&mut talk(8, -10.0, -75.0));
        let mut phrase = talk(4, -34.0, -75.0);
        voice.level(&mut phrase);
        let (first, then) = (heard(&phrase[..2 * CHANNELS * RATE as usize], 2).0, heard(&phrase, 2).0);
        assert!(first > -34.0, "its first two seconds come out at {first} dB");
        assert!((then - TARGET).abs() < 4.0, "the next two at {then} dB");
    }

    #[test]
    fn a_shout_after_a_quiet_voice_stays_below_full_scale() {
        let mut voice = Voice::default();
        voice.level(&mut talk(6, -42.0, -75.0));
        let mut shout = talk(2, -8.0, -75.0);
        voice.level(&mut shout);
        let over = shout.iter().filter(|x| x.abs() > 1.0).count();
        assert!(over < shout.len() / 500, "{over} of {} samples are left to the limiter", shout.len());
    }
}
