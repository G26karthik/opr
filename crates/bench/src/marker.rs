//! Frame-number marker: a strip of black and white cells in the top left corner, so that a
//! recorded frame can be matched with the reference frame it shows.
//!
//! Cells are 16x16 pixels (one macroblock) so that compression and chroma subsampling cannot blur
//! them. Layout: a 1 and a 0 as guard, 16 bits of the number (MSB first), 4 check bits.
use crate::gfx::Rect;

const CELL: usize = 16;
const CELLS: usize = 22;

pub const RECT: Rect = Rect::new(0, 0, (CELL * CELLS) as i32, CELL as i32);

fn cells(n: u16) -> [bool; CELLS] {
    let check = (n ^ n >> 4 ^ n >> 8 ^ n >> 12 ^ 0xA) & 0xF;
    let word = 0b10 << 20 | u32::from(n) << 4 | u32::from(check);
    std::array::from_fn(|i| word >> (CELLS - 1 - i) & 1 == 1)
}

/// Draws the marker into a BGRA frame.
pub fn draw(bgra: &mut [u8], stride: usize, n: u16) {
    let bits = cells(n);
    for y in 0..CELL {
        let row = &mut bgra[y * stride..][..CELL * CELLS * 4];
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = if bits[x / CELL] { 255 } else { 0 };
            *px = [v, v, v, 255];
        }
    }
}

/// Reads the marker from the luma plane (limited range). `None` when the strip is missing or damaged.
pub fn read(luma: &[u8], width: usize) -> Option<u16> {
    let bit = |i: usize| {
        let (x0, y0) = (i * CELL + CELL / 4, CELL / 4);
        let sum: u32 =
            (y0..y0 + CELL / 2).flat_map(|y| (x0..x0 + CELL / 2).map(move |x| u32::from(luma[y * width + x]))).sum();
        sum / (CELL * CELL / 4) as u32 >= 126 // halfway between black 16 and white 235
    };
    let word = (0..CELLS).fold(0u32, |w, i| w << 1 | u32::from(bit(i)));
    let n = (word >> 4) as u16;
    (word >> 20 == 0b10 && cells(n) == std::array::from_fn(|i| word >> (CELLS - 1 - i) & 1 == 1)).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{bgra_to_yuv, Range};

    #[test]
    fn survives_nv12_conversion_and_rejects_damage() {
        let (w, h) = (640usize, 64usize);
        let mut bgra = vec![128u8; w * h * 4];
        let mut yuv = vec![0u8; w * h * 3 / 2];
        for n in [0u16, 1, 0xA5A5, 0xFFFF, 4321] {
            draw(&mut bgra, w * 4, n);
            bgra_to_yuv(&bgra, w * 4, w, h, Range::Limited, false, &mut yuv);
            assert_eq!(read(&yuv, w), Some(n));
        }
        for y in 0..CELL {
            yuv[y * w..][..CELL].fill(16); // the first guard cell turns black
        }
        assert_eq!(read(&yuv, w), None);
    }
}
