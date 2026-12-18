//! A tiny luma picture of the screen for `refs`, read back from the GPU: a few rows of the texture, each
//! averaged down to a few columns. Costs a copy and a wait for the GPU, so it is taken only when asked for.

use super::{
    capture::Screen,
    device::{Gpu, fail},
};
use crate::Result;
use windows::Win32::Graphics::{
    Direct3D11::*,
    Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
};

pub(super) const COLUMNS: usize = 64;
pub(super) const ROWS: usize = 18;

/// The staging texture that the rows are copied into, made again when the picture changes its width.
#[derive(Default)]
pub(super) struct Reader(Option<(u32, ID3D11Texture2D)>);

impl Reader {
    /// `ROWS` evenly spaced rows of the picture, each as `COLUMNS` mean luma values.
    // shortcut: it looks at the screen, not at the composed frame, so a zoom or a camera does not count as
    // a change of picture; upgrade when a recording with those shows a wrong match.
    pub fn look(&mut self, gpu: &Gpu, screen: &Screen) -> Result<Vec<u8>> {
        let err = fail("Reading the screen");
        let (w, h) = screen.size;
        if w < COLUMNS as u32 || h < ROWS as u32 {
            return Err(crate::Error::Unsupported("the picture is too small to compare".into()));
        }
        if self.0.as_ref().is_none_or(|(width, _)| *width != w) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: ROWS as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            unsafe { gpu.dev.CreateTexture2D(&desc, None, Some(&mut tex)) }.map_err(&err)?;
            self.0 = Some((w, tex.expect("set on success")));
        }
        let staging = &self.0.as_ref().expect("made above").1;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let mut thumb = vec![0u8; COLUMNS * ROWS];
        unsafe {
            for row in 0..ROWS as u32 {
                let y = screen.origin.1 + (row * 2 + 1) * h / (ROWS as u32 * 2);
                let from = D3D11_BOX {
                    left: screen.origin.0,
                    top: y,
                    front: 0,
                    right: screen.origin.0 + w,
                    bottom: y + 1,
                    back: 1,
                };
                gpu.ctx.CopySubresourceRegion(staging, 0, 0, row, 0, &screen.tex, 0, Some(&from));
            }
            gpu.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(&err)?;
            let (pitch, w) = (mapped.RowPitch as usize, w as usize);
            for row in 0..ROWS {
                // SAFETY: the mapping holds `ROWS` rows of `pitch` bytes, each with `w` pixels, until `Unmap`.
                let pixels = std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * pitch), w * 4);
                for col in 0..COLUMNS {
                    let part = &pixels[col * w / COLUMNS * 4..(col + 1) * w / COLUMNS * 4];
                    let sum: u32 = part
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|p| 19 * u32::from(p[0]) + 183 * u32::from(p[1]) + 54 * u32::from(p[2]))
                        .sum();
                    thumb[row * COLUMNS + col] = (sum / (part.len() as u32 / 4) / 256) as u8;
                }
            }
            gpu.ctx.Unmap(staging, 0);
        }
        Ok(thumb)
    }
}
