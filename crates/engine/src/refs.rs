//! Which pictures to keep as long-term references: when the screen comes back to a picture seen before
//! (alt-tab back, a slide deck going back), an encoder that kept it predicts from it instead of coding a
//! near-intra frame. Pure bookkeeping on tiny luma thumbnails; the encoder backend does the marking.

use crate::{schedule::SMALL, video::Change};

/// Long-term reference slots wanted. Two cover the alt-tab case; four gave the same bytes and eight were worse
/// on AMD (measured, docs/dev/research/compression.md).
#[cfg(not(target_os = "macos"))]
pub(crate) const KEPT: u32 = 2;
/// Encoded frames a picture has to stay before it is worth keeping: text on a slide settles within these.
const STABLE: u32 = 5;
/// Consecutive big changes (video, scrolling) that are looked at; later ones are not worth a thumbnail each.
/// shortcut: a return to a kept picture in the middle of continuous motion is missed, when it matters look
/// again every few frames.
const LOOKS: u32 = 4;
/// Mean absolute luma difference (of 255) below which two thumbnails are the same picture. Text edits,
/// carets and video thumbnails stay under it; another page of text lies far above it.
const SAME: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    /// Keep the next frame in this slot.
    Mark(usize),
    /// Predict the next frame from this slot.
    Use(usize),
}

pub(crate) struct Refs {
    slots: Vec<Option<(Vec<u8>, u64)>>,
    /// Using one slot discards the others (measured on AMD; NVIDIA keeps them).
    drops_unused: bool,
    clock: u64,
    /// Encoded frames since the last new picture.
    quiet: u32,
    /// The current picture is not in a slot yet.
    unkept: bool,
    /// Big changes in a row.
    busy: u32,
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).map(|(a, b)| u32::from(a.abs_diff(*b))).sum::<u32>() < SAME * a.len() as u32
}

impl Refs {
    pub fn new(slots: usize, drops_unused: bool) -> Self {
        Self { slots: vec![None; slots], drops_unused, clock: 0, quiet: 0, unkept: true, busy: 0 }
    }

    /// The action for the frame about to be encoded. `change` is what the screen did since the last frame;
    /// `look` makes the thumbnail of the current picture and is called only when the answer needs it.
    pub fn step(&mut self, change: Option<Change>, key: bool, look: &mut dyn FnMut() -> Option<Vec<u8>>) -> Action {
        self.clock += 1;
        self.quiet += 1;
        if key {
            // A key frame forgets every long-term reference (measured on NVIDIA; AMD is not known to differ).
            self.slots.fill(None);
            (self.quiet, self.unkept) = (0, true);
            return Action::None;
        }
        let big = change.is_some_and(|c| c.area > SMALL);
        self.busy = if big { self.busy + 1 } else { 0 };
        if big {
            (self.quiet, self.unkept) = (0, true);
            if self.busy > LOOKS {
                return Action::None;
            }
            let Some(now) = look() else { return Action::None };
            let found = self.slots.iter().position(|s| s.as_ref().is_some_and(|(t, _)| same(t, &now)));
            if let Some(k) = found {
                self.unkept = false;
                if self.drops_unused {
                    for (i, s) in self.slots.iter_mut().enumerate() {
                        if i != k {
                            *s = None;
                        }
                    }
                }
                self.slots[k].as_mut().expect("found").1 = self.clock;
                return Action::Use(k);
            }
        } else if self.unkept && self.quiet >= STABLE {
            self.unkept = false;
            let Some(now) = look() else { return Action::None };
            let k = self
                .slots
                .iter()
                .position(|s| s.as_ref().is_some_and(|(t, _)| same(t, &now)))
                .or_else(|| self.slots.iter().position(Option::is_none))
                .or_else(|| (0..self.slots.len()).min_by_key(|&i| self.slots[i].as_ref().map_or(0, |s| s.1)))
                .expect("at least one slot");
            self.slots[k] = Some((now, self.clock));
            return Action::Mark(k);
        }
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIG_CHANGE: Option<Change> = Some(Change::WHOLE);
    const SMALL_CHANGE: Option<Change> = Some(Change { area: 0.001 });

    /// A picture of 8 cells that differs from the others by its number.
    fn picture(n: u8) -> Vec<u8> {
        (0..8).map(|i| n.wrapping_mul(40).wrapping_add(i * 3)).collect()
    }

    /// Feeds one frame; `shown` is the picture on screen.
    fn go(r: &mut Refs, change: Option<Change>, shown: u8) -> Action {
        r.step(change, false, &mut || Some(picture(shown)))
    }

    /// Frames of one picture until it is kept, then the first frame back at it after another picture.
    fn settle(r: &mut Refs, n: u8) -> Action {
        let mut action = go(r, BIG_CHANGE, n);
        for _ in 0..STABLE {
            if action != Action::None && !matches!(action, Action::Use(_)) {
                break;
            }
            action = go(r, SMALL_CHANGE, n);
        }
        action
    }

    #[test]
    fn a_settled_picture_is_kept_once() {
        let mut r = Refs::new(2, false);
        assert_eq!(settle(&mut r, 1), Action::Mark(0));
        assert!((0..20).all(|_| go(&mut r, SMALL_CHANGE, 1) == Action::None));
    }

    #[test]
    fn a_return_uses_the_slot_that_holds_the_picture() {
        let mut r = Refs::new(2, false);
        assert_eq!(settle(&mut r, 1), Action::Mark(0));
        assert_eq!(settle(&mut r, 2), Action::Mark(1));
        assert_eq!(go(&mut r, BIG_CHANGE, 1), Action::Use(0));
        // A new picture that is not kept, and a return to the other one.
        assert_eq!(go(&mut r, BIG_CHANGE, 3), Action::None);
        assert_eq!(go(&mut r, BIG_CHANGE, 2), Action::Use(1));
    }

    #[test]
    fn continuous_motion_is_not_looked_at_every_frame() {
        let mut r = Refs::new(2, false);
        let mut looks = 0;
        for _ in 0..100 {
            r.step(BIG_CHANGE, false, &mut || {
                looks += 1;
                Some(picture(1))
            });
        }
        assert_eq!(looks, LOOKS);
    }

    #[test]
    fn a_picture_that_does_not_settle_is_not_kept() {
        let mut r = Refs::new(2, false);
        go(&mut r, BIG_CHANGE, 1);
        for n in 2..10 {
            assert_eq!(go(&mut r, BIG_CHANGE, n), Action::None);
        }
    }

    #[test]
    fn the_least_recently_used_slot_is_replaced() {
        let mut r = Refs::new(2, false);
        settle(&mut r, 1);
        settle(&mut r, 2);
        assert_eq!(go(&mut r, BIG_CHANGE, 1), Action::Use(0));
        assert_eq!(settle(&mut r, 3), Action::Mark(1));
    }

    #[test]
    fn using_a_slot_discards_the_others_where_the_encoder_does() {
        let mut r = Refs::new(2, true);
        settle(&mut r, 1);
        settle(&mut r, 2);
        assert_eq!(go(&mut r, BIG_CHANGE, 1), Action::Use(0));
        assert_eq!(go(&mut r, BIG_CHANGE, 2), Action::None, "picture 2 is gone");
    }

    #[test]
    fn a_key_frame_forgets_everything_and_the_picture_is_kept_again() {
        let mut r = Refs::new(2, false);
        settle(&mut r, 1);
        assert_eq!(r.step(None, true, &mut || None), Action::None);
        assert_eq!(settle(&mut r, 1), Action::Mark(0));
    }

    #[test]
    fn no_thumbnail_means_no_action() {
        let mut r = Refs::new(2, false);
        for _ in 0..10 {
            assert_eq!(r.step(BIG_CHANGE, false, &mut || None), Action::None);
        }
    }
}
