//! Stores a picture exactly, as an I slice that every H.264 decoder reads.
//!
//! The lossless mode of H.264 belongs to a profile that few players know. It is not needed: at the finest quantiser, the
//! values that a block of 4x4 pixels can decode to lie closer together than whole numbers. So there are always levels
//! that round to exactly the pixels wanted: nine times in ten the nearest ones, otherwise neighbours of them. Because
//! every block comes out exact, the picture itself is what a decoder predicts from, and nothing is decoded on the way.

use super::sps::BitWriter;
use crate::frame::Nv12;
use std::array::from_fn;

/// A block of 16x16 pixels may take 3200 bits (H.264 A.3.1). Noise can need more and is then stored as it is.
const MOST: usize = 3000;

/// Adds `p`, whose size is in whole blocks of 16x16, to the slice header `out`, which states quantiser 0.
/// `large`: blocks have to say that they do not use the 8x8 transform.
pub(super) fn slice(mut out: BitWriter, p: &Nv12, large: bool) -> Vec<u8> {
    let (columns, rows) = (p.w as usize / 16, p.h as usize / 16);
    let mut writer = Writer {
        p,
        large,
        cabac: Cabac::new(),
        raw: Grid::new(columns, rows, false),
        ways: Grid::new(columns * 4, rows * 4, OUTSIDE),
        chroma_ways: Grid::new(columns, rows, 0),
        empty: Grid::new(columns * 2, rows * 2, false),
        chroma: Grid::new(columns, rows, 0),
        means: from_fn(|_| Grid::new(columns, rows, true)),
        coded: [4, 2, 2].map(|n| Grid::new(columns * n, rows * n, true)),
    };
    for y in 0..rows {
        for x in 0..columns {
            let before = writer.cabac.clone();
            if writer.block(x, y).is_none() || writer.cabac.w.bits > MOST {
                writer.cabac = before;
                writer.pixels(&mut out, x, y);
            }
            writer.cabac.end((x, y) == (columns - 1, rows - 1));
            writer.cabac.hand_over(&mut out);
        }
    }
    out.bytes
}

/// One value for each block of a picture, and one for everything outside.
struct Grid<T> {
    row: usize,
    cells: Vec<T>,
}

impl<T: Copy> Grid<T> {
    fn new(w: usize, h: usize, outside: T) -> Self {
        Self { row: w + 1, cells: vec![outside; (w + 1) * (h + 1)] }
    }

    fn set(&mut self, x: usize, y: usize, value: T) {
        self.cells[(y + 1) * self.row + x + 1] = value;
    }

    /// The values to the left and above.
    fn near(&self, x: usize, y: usize) -> [T; 2] {
        let at = (y + 1) * self.row + x + 1;
        [self.cells[at - 1], self.cells[at - self.row]]
    }

    /// Which of four contexts the two neighbours choose.
    fn context(&self, x: usize, y: usize, is: impl Fn(T) -> bool) -> usize {
        let [left, above] = self.near(x, y).map(|v| usize::from(is(v)));
        left + 2 * above
    }
}

/// What a block is predicted from; for 4x4 pixels of luma these are modes 0, 1 and 2 of the standard.
#[derive(Clone, Copy)]
enum From {
    Above,
    Left,
    Mean(i32),
}
const MEAN: u8 = 2;
const OUTSIDE: u8 = 9;

struct Writer<'a> {
    p: &'a Nv12,
    large: bool,
    cabac: Cabac,
    /// Blocks of 16x16 pixels stored as they are.
    raw: Grid<bool>,
    ways: Grid<u8>,
    chroma_ways: Grid<u8>,
    /// Blocks of 8x8 pixels that are just what was predicted.
    empty: Grid<bool>,
    /// The levels a block has for its colour: 0 none, 1 means alone, 2 all.
    chroma: Grid<u8>,
    /// Which of the blocks of levels are not all zero: the means of the two colour planes, and the 4x4 blocks of the
    /// three planes. Outside counts as such.
    means: [Grid<bool>; 2],
    coded: [Grid<bool>; 3],
}

impl Writer<'_> {
    fn pixel(&self, plane: usize, x: usize, y: usize) -> i32 {
        let (w, h) = (self.p.w as usize, self.p.h as usize);
        self.p.data[if plane == 0 { y * w + x } else { (h + y) * w + 2 * x + plane - 1 }].into()
    }

    /// How the 4x4 pixels at `x`, `y` differ from a prediction for the larger block that starts at `left`, `top`.
    fn off(&self, plane: usize, (x, y): (usize, usize), (left, top): (usize, usize), from: From) -> [i32; 16] {
        from_fn(|i| {
            let (x, y) = (x + i % 4, y + i / 4);
            self.pixel(plane, x, y)
                - match from {
                    From::Above => self.pixel(plane, x, top - 1),
                    From::Left => self.pixel(plane, left - 1, y),
                    From::Mean(v) => v,
                }
        })
    }

    /// The best mode for the 4x4 pixels of luma at `x`, `y`, `usual` when it is as good, and what it leaves.
    fn predict(&self, x: usize, y: usize, usual: u8) -> (u8, [i32; 16]) {
        let above = || (0..4).map(|i| self.pixel(0, x + i, y - 1)).sum::<i32>();
        let left = || (0..4).map(|i| self.pixel(0, x - 1, y + i)).sum::<i32>();
        let mean = match (x > 0, y > 0) {
            (true, true) => (left() + above() + 4) >> 3,
            (true, false) => (left() + 2) >> 2,
            (false, true) => (above() + 2) >> 2,
            (false, false) => 128,
        };
        let ways = [(0, y > 0, From::Above), (1, x > 0, From::Left), (MEAN, true, From::Mean(mean))];
        let offs = ways.into_iter().filter(|w| w.1).map(|(way, _, from)| (way, self.off(0, (x, y), (x, y), from)));
        offs.min_by_key(|(way, off)| (size(off), *way != usual)).expect("the mean is always there")
    }

    /// Writes a block of 16x16 pixels as predictions and levels. None when some pixels cannot be met.
    fn block(&mut self, x: usize, y: usize) -> Option<()> {
        self.cabac.decide(KIND + self.raw.near(x, y).iter().filter(|&&raw| raw).count(), false);
        if self.large {
            self.cabac.decide(LARGE, false);
        }
        // Blocks of 4x4 go in the order of a Z, and so do the four Z in each other.
        let place = |i: usize| (4 * x + (i & 1) + (i >> 1 & 2), 4 * y + (i >> 1 & 1) + (i >> 2 & 2));
        let mut luma = [[0; 16]; 16];
        for (i, luma) in luma.iter_mut().enumerate() {
            let (x, y) = place(i);
            let usual = match self.ways.near(x, y) {
                [OUTSIDE, _] | [_, OUTSIDE] => MEAN,
                [left, above] => left.min(above),
            };
            let (way, off) = self.predict(4 * x, 4 * y, usual);
            self.ways.set(x, y, way);
            self.cabac.decide(USUAL, way == usual);
            if way != usual {
                let other = way - u8::from(way > usual);
                (0..3).for_each(|bit| self.cabac.decide(USUAL + 1, other >> bit & 1 == 1));
            }
            *luma = levels(&off, None)?;
        }

        // The colour continues the row above or the column to the left; the corner has neither.
        let ways = [(0, x + y == 0, From::Mean(128)), (1, x > 0, From::Left), (2, y > 0, From::Above)];
        let offs = ways.into_iter().filter(|w| w.1).map(|(way, _, from)| {
            let (left, top) = (8 * x, 8 * y);
            let block = |plane, i| self.off(plane, (left + i % 2 * 4, top + i / 2 * 4), (left, top), from);
            (way, [1, 2].map(|plane| from_fn::<_, 4, _>(|i| block(plane, i))))
        });
        let (way, offs) = offs.min_by_key(|(_, offs)| offs.iter().flatten().map(size).sum::<i32>())?;
        let [blue, red] = offs.map(|off| chroma_levels(&off));
        let colours = [blue?, red?];
        let kind = match colours {
            _ if colours.iter().any(|c| c.1 != [[0; 16]; 4]) => 2,
            _ if colours.iter().any(|c| c.0 != [0; 4]) => 1,
            _ => 0,
        };
        let context = CHROMA_WAY + self.chroma_ways.near(x, y).iter().filter(|&&way| way != 0).count();
        self.cabac.decide(context, way > 0);
        if way > 0 {
            self.cabac.decide(CHROMA_WAY + 3, way > 1);
        }
        if way > 1 {
            self.cabac.decide(CHROMA_WAY + 3, false);
        }
        self.chroma_ways.set(x, y, way);

        // Which quarters, and which part of the colour, have levels at all.
        let full: [bool; 4] = from_fn(|i| luma[4 * i..][..4] != [[0; 16]; 4]);
        for (i, full) in full.into_iter().enumerate() {
            let (x, y) = (2 * x + i % 2, 2 * y + i / 2);
            self.cabac.decide(FULL + self.empty.context(x, y, |empty| empty), full);
            self.empty.set(x, y, !full);
        }
        self.cabac.decide(FULL + 4 + self.chroma.context(x, y, |kind| kind > 0), kind > 0);
        if kind > 0 {
            self.cabac.decide(FULL + 8 + self.chroma.context(x, y, |kind| kind == 2), kind == 2);
        }
        self.chroma.set(x, y, kind);
        if kind > 0 || full.contains(&true) {
            self.cabac.decide(QP_DELTA, false);
        }

        let c = &mut self.cabac;
        for (i, luma) in luma.iter().enumerate() {
            let (x, y) = place(i);
            let near = self.coded[0].context(x, y, |coded| coded);
            let coded = full[i / 4] && c.levels(&ZIGZAG.map(|i| luma[i]), LUMA, near);
            self.coded[0].set(x, y, coded);
        }
        for (means, (levels, _)) in self.means.iter_mut().zip(&colours) {
            let near = means.context(x, y, |coded| coded);
            let coded = kind > 0 && c.levels(levels, CHROMA_MEANS, near);
            means.set(x, y, coded);
        }
        for (grid, (_, blocks)) in self.coded[1..].iter_mut().zip(&colours) {
            for (i, levels) in blocks.iter().enumerate() {
                let (x, y) = (2 * x + i % 2, 2 * y + i / 2);
                let near = grid.context(x, y, |coded| coded);
                let coded = kind == 2 && c.levels(&ZIGZAG.map(|i| levels[i])[1..], CHROMA, near);
                grid.set(x, y, coded);
            }
        }
        Some(())
    }

    /// Writes a block of 16x16 pixels as it is, which later blocks take for one with everything in it.
    fn pixels(&mut self, out: &mut BitWriter, x: usize, y: usize) {
        self.cabac.decide(KIND + self.raw.near(x, y).iter().filter(|&&raw| raw).count(), true);
        self.cabac.end(true);
        self.cabac.hand_over(out);
        while !out.bits.is_multiple_of(8) {
            out.put(0, 1);
        }
        for (plane, n) in [16, 8, 8].into_iter().enumerate() {
            let at = (0..n * n).map(|i| (n * x + i % n, n * y + i / n));
            out.bytes.extend(at.map(|(x, y)| self.pixel(plane, x, y) as u8));
        }
        out.bits = out.bytes.len() * 8;
        (self.cabac.low, self.cabac.range, self.cabac.open, self.cabac.first) = (0, 510, 0, true);

        self.raw.set(x, y, true);
        self.chroma_ways.set(x, y, 0);
        self.chroma.set(x, y, 2);
        self.means.iter_mut().for_each(|grid| grid.set(x, y, true));
        for i in 0..16 {
            self.ways.set(4 * x + i % 4, 4 * y + i / 4, MEAN);
            self.coded[0].set(4 * x + i % 4, 4 * y + i / 4, true);
        }
        for i in 0..4 {
            self.empty.set(2 * x + i % 2, 2 * y + i / 2, false);
            self.coded[1..].iter_mut().for_each(|grid| grid.set(2 * x + i % 2, 2 * y + i / 2, true));
        }
    }
}

fn size(off: &[i32; 16]) -> i32 {
    off.iter().map(|v| v.abs()).sum()
}

/// Applies `f` to the rows of a block of 4x4, then hands it over with rows and columns exchanged.
fn turn(m: [i32; 16], f: impl Fn([i32; 4]) -> [i32; 4]) -> [i32; 16] {
    let rows: [[i32; 4]; 4] = from_fn(|y| f(from_fn(|x| m[4 * y + x])));
    from_fn(|i| rows[i % 4][i / 4])
}

/// What a decoder makes of levels at quantiser 0 (H.264 8.5.12). `mean` stands in for the first one, already scaled.
fn decoded(levels: &[i32; 16], mean: Option<i32>) -> [i32; 16] {
    let mut m: [i32; 16] = from_fn(|i| levels[i] * [10, 13, 16][i % 2 + i / 4 % 2]);
    m[0] = mean.unwrap_or(m[0]);
    let line = |[a, b, c, d]: [i32; 4]| {
        let (e, f, g, h) = (a + c, a - c, (b >> 1) - d, b + (d >> 1));
        [e + h, f + g, f - g, e - h]
    };
    turn(turn(m, line), line).map(|v| (v + 32) >> 6)
}

/// The levels that a decoder turns into exactly `off`, with a first one (`mean`) that is given, or not.
fn levels(off: &[i32; 16], mean: Option<i32>) -> Option<[i32; 16]> {
    let line = |[a, b, c, d]: [i32; 4]| [a + b + c + d, 2 * (a - d) + b - c, a - b - c + d, a - d - 2 * (b - c)];
    let ideal = turn(turn(*off, line), line).map(|v| 64 * v);
    let step: [i32; 16] = from_fn(|i| [160, 260, 400][i % 2 + i / 4 % 2]);
    let nearest: [i32; 16] = from_fn(|i| if i == 0 && mean.is_some() { 0 } else { rounded(ideal[i], step[i]) });
    // Those that were rounded the most come first, and go the other way: alone, then together.
    let rest: [i32; 16] = from_fn(|i| ideal[i] - nearest[i] * step[i]);
    let mut order: [usize; 16] = from_fn(|i| i);
    order.sort_by_key(|&i| if i == 0 && mean.is_some() { 1 } else { -rest[i].abs() * 1000 / step[i] });
    (0..1 << 12).find_map(|others: u32| {
        let mut levels = nearest;
        for &i in order[..12].iter().enumerate().filter(|(bit, _)| others >> bit & 1 == 1).map(|(_, i)| i) {
            levels[i] += if rest[i] < 0 { -1 } else { 1 };
        }
        (decoded(&levels, mean) == *off).then_some(levels)
    })
}

/// The levels of 8x8 pixels of one colour plane: the means of its four blocks together, then the blocks without them.
fn chroma_levels(off: &[[i32; 16]; 4]) -> Option<([i32; 4], [[i32; 16]; 4])> {
    let mix = |[a, b, c, d]: [i32; 4]| [a + b + c + d, a - b + c - d, a + b - c - d, a - b - c + d];
    let levels_of_means = mix(off.map(|block| block.iter().sum())).map(|v| rounded(v, 5));
    let means = mix(levels_of_means);
    let mut blocks = [[0; 16]; 4];
    for ((block, off), mean) in blocks.iter_mut().zip(off).zip(means) {
        *block = levels(off, Some(5 * mean))?;
    }
    Some((levels_of_means, blocks))
}

fn rounded(v: i32, by: i32) -> i32 {
    (2 * v + by).div_euclid(2 * by)
}

const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

/// The CABAC encoder (H.264 9.3.4).
#[derive(Clone)]
struct Cabac {
    w: BitWriter,
    low: u32,
    range: u32,
    /// Bits whose value the next carry decides.
    open: u32,
    first: bool,
    /// Probability state and most probable symbol of each context.
    contexts: [(u8, bool); 400],
}

// The first context of each kind of decision (H.264 table 9-34).
const KIND: usize = 3;
const QP_DELTA: usize = 60;
const CHROMA_WAY: usize = 64;
const USUAL: usize = 68;
const FULL: usize = 73;
const LARGE: usize = 399;
/// Of levels: whether there are any, which are not zero, which of those is the last, and how large they are.
const LUMA: [usize; 4] = [93, 134, 195, 247];
const CHROMA_MEANS: [usize; 4] = [97, 149, 210, 257];
const CHROMA: [usize; 4] = [101, 152, 213, 266];

/// The start values in I slices (H.264 tables 9-12 to 9-33): n alone, because m is multiplied by the quantiser, 0.
#[rustfmt::skip]
const START: [(usize, &[i32]); 9] = [
    (KIND, &[-15, 54, 74]),
    (QP_DELTA, &[41]),
    (CHROMA_WAY, &[83, 86, 97, 72, 41, 62]),
    (FULL, &[127, 102, 82, 74, 107, 127, 127, 127, 95, 127, 114, 127]),
    (LUMA[0], &[70, 93, 90, 127, 74, 97, 91, 127, 56, 82, 76, 125]),
    (LUMA[1], &[
        108, 100, 101, 91, 94, 88, 84, 86, 83, 87, 94, 70, 72, 74, 59, 102, 100, 95, 75, 72, 75, 71, 46, 69, 62, 65, 37,
        72, 57, 54, 62, 72,
    ]),
    (LUMA[2], &[
        -19, -17, -17, -25, -20, -23, -27, -23, -28, -17, -11, -15, -6, 1, 17, -6, 3, 22, -16, -4, -8, -3, 3, 5, 0, 16,
        22, 48, 37, 60, 68, 97,
    ]),
    (LUMA[3], &[
        92, 55, 60, 62, 65, 73, 76, 80, 88, 110, 97, 84, 79, 73, 74, 86, 96, 97, 117, 78, 33, 48, 53, 62, 71, 79, 86, 90,
        97,
    ]),
    (LARGE, &[21]),
];

impl Cabac {
    fn new() -> Self {
        let mut contexts = [(0, false); 400];
        for (at, values) in START {
            for (context, n) in contexts[at..].iter_mut().zip(values) {
                let state = n.clamp(&1, &126);
                *context = if *state <= 63 { ((63 - state) as u8, false) } else { ((state - 64) as u8, true) };
            }
        }
        Self { w: BitWriter::default(), low: 0, range: 510, open: 0, first: true, contexts }
    }

    fn hand_over(&mut self, out: &mut BitWriter) {
        let done = std::mem::take(&mut self.w);
        out.copy(&done.bytes, 0, done.bits);
    }

    /// Writes a block of levels, which starts with whether there are any.
    fn levels(&mut self, levels: &[i32], [any, set, last, large]: [usize; 4], near: usize) -> bool {
        let end = levels.iter().rposition(|&l| l != 0);
        self.decide(any + near, end.is_some());
        let Some(end) = end else { return false };
        for (i, &l) in levels[..levels.len() - 1].iter().enumerate().take(end + 1) {
            self.decide(set + i, l != 0);
            if l != 0 {
                self.decide(last + i, i == end);
            }
        }
        let (mut ones, mut more) = (0, 0);
        for l in levels[..=end].iter().rev().filter(|&&l| l != 0) {
            let size = l.unsigned_abs() - 1;
            self.decide(large + if more > 0 { 0 } else { 4.min(1 + ones) }, size > 0);
            if size > 0 {
                let context = large + 5 + more.min(if levels.len() == 4 { 3 } else { 4 });
                for n in 1..14.min(size + 1) {
                    self.decide(context, size > n);
                }
                if size >= 14 {
                    self.golomb(size - 14);
                }
                more += 1;
            } else {
                ones += 1;
            }
            self.even(*l < 0);
        }
        true
    }

    /// An Exp-Golomb code of even decisions.
    fn golomb(&mut self, v: u32) {
        let n = (v + 1).ilog2();
        (0..n).for_each(|_| self.even(true));
        self.even(false);
        (0..n).rev().for_each(|bit| self.even((v + 1) >> bit & 1 == 1));
    }

    fn decide(&mut self, context: usize, bit: bool) {
        let (state, likely) = &mut self.contexts[context];
        let rare = u32::from(RANGE_LPS[usize::from(*state)][(self.range >> 6 & 3) as usize]);
        self.range -= rare;
        if bit == *likely {
            *state = (*state + 1).min(62);
        } else {
            self.low += self.range;
            self.range = rare;
            *likely ^= *state == 0;
            *state = NEXT_LPS[usize::from(*state)];
        }
        self.renormalise();
    }

    /// A decision that is as likely as not, without a context.
    fn even(&mut self, bit: bool) {
        self.low = 2 * self.low + if bit { self.range } else { 0 };
        self.carry(2);
    }

    /// The decision that ends the CABAC data: at the last block, and before pixels stored as they are.
    fn end(&mut self, bit: bool) {
        self.range -= 2;
        if !bit {
            return self.renormalise();
        }
        self.low += self.range;
        self.range = 2;
        self.renormalise();
        self.put(self.low >> 9 & 1);
        self.w.put(self.low >> 7 & 3 | 1, 2);
    }

    fn renormalise(&mut self) {
        while self.range < 256 {
            self.carry(1);
            self.range <<= 1;
            self.low <<= 1;
        }
    }

    /// Takes the highest bit out of `low`, which counts in units of `unit` here.
    fn carry(&mut self, unit: u32) {
        match self.low / unit {
            0..256 => self.put(0),
            512.. => {
                self.low -= 512 * unit;
                self.put(1);
            }
            _ => {
                self.low -= 256 * unit;
                self.open += 1;
            }
        }
    }

    fn put(&mut self, bit: u32) {
        if !std::mem::take(&mut self.first) {
            self.w.put(bit, 1);
        }
        for _ in 0..std::mem::take(&mut self.open) {
            self.w.put(1 - bit, 1);
        }
    }
}

/// rangeTabLPS (H.264 table 9-44).
#[rustfmt::skip]
const RANGE_LPS: [[u8; 4]; 64] = [
    [128, 176, 208, 240], [128, 167, 197, 227], [128, 158, 187, 216], [123, 150, 178, 205],
    [116, 142, 169, 195], [111, 135, 160, 185], [105, 128, 152, 175], [100, 122, 144, 166],
    [95, 116, 137, 158], [90, 110, 130, 150], [85, 104, 123, 142], [81, 99, 117, 135],
    [77, 94, 111, 128], [73, 89, 105, 122], [69, 85, 100, 116], [66, 80, 95, 110],
    [62, 76, 90, 104], [59, 72, 86, 99], [56, 69, 81, 94], [53, 65, 77, 89],
    [51, 62, 73, 85], [48, 59, 69, 80], [46, 56, 66, 76], [43, 53, 63, 72],
    [41, 50, 59, 69], [39, 48, 56, 65], [37, 45, 54, 62], [35, 43, 51, 59],
    [33, 41, 48, 56], [32, 39, 46, 53], [30, 37, 43, 50], [29, 35, 41, 48],
    [27, 33, 39, 45], [26, 31, 37, 43], [24, 30, 35, 41], [23, 28, 33, 39],
    [22, 27, 32, 37], [21, 26, 30, 35], [20, 24, 29, 33], [19, 23, 27, 31],
    [18, 22, 26, 30], [17, 21, 25, 28], [16, 20, 23, 27], [15, 19, 22, 25],
    [14, 18, 21, 24], [14, 17, 20, 23], [13, 16, 19, 22], [12, 15, 18, 21],
    [12, 14, 17, 20], [11, 14, 16, 19], [11, 13, 15, 18], [10, 12, 15, 17],
    [10, 12, 14, 16], [9, 11, 13, 15], [9, 11, 12, 14], [8, 10, 12, 14],
    [8, 9, 11, 13], [7, 9, 11, 12], [7, 9, 10, 12], [7, 8, 10, 11],
    [6, 8, 9, 11], [6, 7, 9, 10], [6, 7, 8, 9], [2, 2, 2, 2],
];

/// transIdxLPS (H.264 table 9-45).
#[rustfmt::skip]
const NEXT_LPS: [u8; 64] = [
    0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9, 11, 11, 12, 13, 13, 15, 15, 16, 16, 18, 18, 19, 19, 21, 21, 22, 22, 23, 24,
    24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 30, 31, 32, 32, 33, 33, 33, 34, 34, 35, 35, 35, 36, 36, 36, 37, 37,
    37, 38, 38, 63,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_block_can_be_met_exactly() {
        let mut seed = 5u32;
        let mut dice = |most: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 12) as i32 % (2 * most + 1) - most
        };
        for round in 0..20_000 {
            let most = [1, 3, 20, 255][round % 4];
            let off = from_fn(|_| dice(most));
            assert_eq!(decoded(&levels(&off, None).expect("levels for it"), None), off);
            let colour = from_fn(|_| from_fn(|_| dice(most)));
            assert!(chroma_levels(&colour).is_some(), "{colour:?}");
        }
        // Four blocks of 16x16 pixels: noise is stored as it is, a plain picture in next to nothing.
        let picture = |data: Vec<u8>| slice(BitWriter::default(), &Nv12 { w: 32, h: 32, data }, false).len();
        assert!((1536..1550).contains(&picture((0..1536).map(|_| dice(127) as u8).collect())));
        assert!(picture(vec![90; 1536]) < 40);
    }
}
