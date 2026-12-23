//! Composes the screen picture and the layers on the GPU and converts the result to NV12.
//!
//! The screen is converted to NV12 in two passes, luma and chroma, and the layers are blended straight
//! into the planes. A screen that must be scaled or zoomed is first drawn into a BGRA scene texture with
//! the layers over it, and the scene is converted instead; the scene is not made until something needs it.

use super::{
    capture::Screen,
    device::{Gpu, fail},
};
use crate::{
    Result,
    frame::{Image, Layer, Rect},
    zoom::View,
};
use std::{cell::OnceCell, sync::Arc};
use windows::Win32::Graphics::{Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Direct3D11::*, Dxgi::Common::*};

/// The bytecode of an entry of shaders.hlsl, compiled ahead (`D3DCompile`, O3): a recording neither loads the HLSL
/// compiler nor compiles at start. `the_shipped_bytecode_is_compiled_from_shaders_hlsl` keeps it in step with the source.
macro_rules! bytecode {
    ($entry:literal) => {
        include_bytes!(concat!("shaders/", $entry, ".dxbc"))
    };
}

/// An NV12 texture with a render target view for each plane.
pub(super) struct Target {
    pub tex: ID3D11Texture2D,
    luma: ID3D11RenderTargetView,
    chroma: ID3D11RenderTargetView,
}

pub(super) fn texture(
    dev: &ID3D11Device,
    (w, h): (u32, u32),
    format: DXGI_FORMAT,
    bind: D3D11_BIND_FLAG,
    init: Option<&[u8]>,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        ..Default::default()
    };
    // NV12 rows are a byte per pixel; its chroma plane follows the luma plane.
    let pitch = if format == DXGI_FORMAT_NV12 { w } else { w * 4 };
    let data =
        init.map(|d| D3D11_SUBRESOURCE_DATA { pSysMem: d.as_ptr().cast(), SysMemPitch: pitch, SysMemSlicePitch: 0 });
    let mut tex = None;
    unsafe { dev.CreateTexture2D(&desc, data.as_ref().map(std::ptr::from_ref), Some(&mut tex)) }
        .map_err(fail("Creating a texture"))?;
    Ok(tex.expect("set on success"))
}

fn view(dev: &ID3D11Device, tex: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11RenderTargetView> {
    let desc = D3D11_RENDER_TARGET_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    let mut view = None;
    unsafe { dev.CreateRenderTargetView(tex, Some(&desc), Some(&mut view)) }
        .map_err(fail("Creating a render target"))?;
    Ok(view.expect("set on success"))
}

impl Target {
    /// `init` is an NV12 picture to start with.
    pub fn new(gpu: &Gpu, size: (u32, u32), init: Option<&[u8]>) -> Result<Self> {
        let tex = texture(&gpu.dev, size, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, init)?;
        // Y and UV are separate planes of one texture, rendered as R8 and R8G8.
        let (luma, chroma) =
            (view(&gpu.dev, &tex, DXGI_FORMAT_R8_UNORM)?, view(&gpu.dev, &tex, DXGI_FORMAT_R8G8_UNORM)?);
        Ok(Self { tex, luma, chroma })
    }
}

/// The part of a source texture that a pass reads, as the shaders' `window` constant buffer.
#[repr(C)]
#[derive(Clone, Copy)]
struct Window {
    origin: [i32; 2],
    last: [i32; 2],
    size: [i32; 2],
    pad: [i32; 2],
}

impl Window {
    /// The picture of a screen, which may be a part of its texture.
    fn of(screen: &Screen) -> Self {
        let pair = |(x, y): (u32, u32)| [x as i32, y as i32];
        Self { origin: pair(screen.origin), last: pair(screen.last), size: pair(screen.size), pad: [0; 2] }
    }

    /// A texture of size `(w, h)`, all of it.
    fn whole((w, h): (u32, u32)) -> Self {
        Self { origin: [0; 2], last: [w as i32 - 1, h as i32 - 1], size: [w as i32, h as i32], pad: [0; 2] }
    }
}

struct Sprite {
    image: Arc<Image>,
    x: i32,
    y: i32,
    srv: ID3D11ShaderResourceView,
}

impl Sprite {
    /// Some of the sprite lies inside a picture of size `out`.
    fn shows(&self, out: (u32, u32)) -> bool {
        let (w, h) = (self.image.w as i32, self.image.h as i32);
        self.x < out.0 as i32 && self.y < out.1 as i32 && self.x + w > 0 && self.y + h > 0
    }
}

struct Passes {
    scale: Pass,
    sprite: Pass,
    luma: Pass,
    chroma: Pass,
    sprite_luma: Pass,
    sprite_chroma: Pass,
}

/// A pixel shader made the first time a frame needs it, so the driver compiles only the passes in use and not all at
/// once: made together, the AMD driver kept about 8 MB more on the first launch of a new exe (memprobe, 2026-12-23).
struct Pass(&'static [u8], OnceCell<ID3D11PixelShader>);

impl Pass {
    fn new(code: &'static [u8]) -> Self {
        Pass(code, OnceCell::new())
    }

    fn get(&self, dev: &ID3D11Device) -> Result<&ID3D11PixelShader> {
        if let Some(shader) = self.1.get() {
            return Ok(shader);
        }
        let mut shader = None;
        unsafe { dev.CreatePixelShader(self.0, None, Some(&mut shader)) }.map_err(fail("Preparing the compositor"))?;
        Ok(self.1.get_or_init(|| shader.expect("set on success")))
    }
}

/// The BGRA picture that the screen is scaled into and the layers are blended over.
struct Scene {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

impl Scene {
    fn new(dev: &ID3D11Device, out: (u32, u32)) -> Result<Self> {
        let err = fail("Preparing the compositor");
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        let tex = texture(dev, out, DXGI_FORMAT_B8G8R8A8_UNORM, bind, None)?;
        let (mut rtv, mut srv) = (None, None);
        unsafe {
            dev.CreateRenderTargetView(&tex, None, Some(&mut rtv)).map_err(&err)?;
            dev.CreateShaderResourceView(&tex, None, Some(&mut srv)).map_err(&err)?;
        }
        Ok(Self { tex, rtv: rtv.expect("set on success"), srv: srv.expect("set on success") })
    }
}

pub(super) struct Composer {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    out: (u32, u32),
    vs: ID3D11VertexShader,
    ps: Passes,
    bilinear: ID3D11SamplerState,
    /// Premultiplied alpha: the source counts fully, the destination loses what the source covers.
    over: ID3D11BlendState,
    /// Made the first time a frame needs it.
    scene: Option<Scene>,
    /// Holds the `Window` of the pass being drawn.
    window: ID3D11Buffer,
    /// The scene shows the current screen and layers.
    scene_ok: bool,
    sprites: Vec<Sprite>,
    /// The part of the screen shown (click zoom).
    view: View,
}

/// The part of `out` that a picture of `source` size covers: centred, never enlarged, even offsets.
fn fit(source: (u32, u32), out: (u32, u32)) -> Rect {
    let scale = (out.0 as f32 / source.0 as f32).min(out.1 as f32 / source.1 as f32).min(1.0);
    let size = |s: u32, o: u32| ((s as f32 * scale).round() as u32).clamp(1, o);
    let (w, h) = (size(source.0, out.0), size(source.1, out.1));
    Rect { x: (((out.0 - w) / 2) & !1) as i32, y: (((out.1 - h) / 2) & !1) as i32, w, h }
}

impl Composer {
    pub fn new(gpu: &Gpu, out: (u32, u32)) -> Result<Self> {
        let err = fail("Preparing the compositor");
        let (dev, ctx) = (gpu.dev.clone(), gpu.ctx.clone());
        let ps = Passes {
            scale: Pass::new(bytecode!("scale")),
            sprite: Pass::new(bytecode!("sprite")),
            luma: Pass::new(bytecode!("luma")),
            chroma: Pass::new(bytecode!("chroma")),
            sprite_luma: Pass::new(bytecode!("sprite_luma")),
            sprite_chroma: Pass::new(bytecode!("sprite_chroma")),
        };
        let mut vs = None;
        unsafe { dev.CreateVertexShader(bytecode!("vs"), None, Some(&mut vs)) }.map_err(&err)?;

        let sampler = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: D3D11_FLOAT32_MAX,
            ..Default::default()
        };
        let mut bilinear = None;
        unsafe { dev.CreateSamplerState(&sampler, Some(&mut bilinear)) }.map_err(&err)?;

        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut over = None;
        unsafe { dev.CreateBlendState(&blend, Some(&mut over)) }.map_err(&err)?;

        let buffer = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Window>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut window = None;
        unsafe { dev.CreateBuffer(&buffer, None, Some(&mut window)) }.map_err(&err)?;
        Ok(Self {
            dev,
            ctx,
            out,
            vs: vs.expect("set on success"),
            ps,
            bilinear: bilinear.expect("set on success"),
            over: over.expect("set on success"),
            scene: None,
            window: window.expect("set on success"),
            scene_ok: false,
            sprites: Vec::new(),
            view: View::WHOLE,
        })
    }

    /// Renders the picture into `target`. `fresh` says that `screen` changed since the last call.
    pub fn render(&mut self, screen: &Screen, fresh: bool, layers: &[Layer], target: &Target) -> Result<()> {
        let layers: Vec<&Layer> = layers
            .iter()
            .filter(|l| l.image.w > 0 && l.image.h > 0 && l.image.data.len() >= (l.image.w * l.image.h * 4) as usize)
            .collect();
        unsafe {
            self.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx.PSSetSamplers(0, Some(&[Some(self.bilinear.clone())]));
            self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.window.clone())]));
        }
        let (mut source, mut from) = (screen.view(), Window::of(screen));
        // A blank screen is one pixel, which the passes read for every pixel of the frame.
        let unscaled = screen.size == self.out || screen.size == Screen::BLANK;
        // Layers over the screen as it is go straight into the planes: through the scene, every camera
        // picture would cost a full size texture and a copy of the screen.
        let direct = unscaled && !self.view.zoomed();
        let changed = self.sync(&layers)?;
        if direct {
            self.scene_ok = false;
        } else {
            if self.scene.is_none() {
                self.scene = Some(Scene::new(&self.dev, self.out)?);
            }
            if fresh || changed || !self.scene_ok {
                self.draw_scene(screen)?;
                self.scene_ok = true;
            }
            (source, from) = (&self.scene.as_ref().expect("made above").srv, Window::whole(self.out));
        }
        let (w, h) = self.out;
        self.draw(self.ps.luma.get(&self.dev)?, source, from, &target.luma, Rect { x: 0, y: 0, w, h }, false);
        self.draw(
            self.ps.chroma.get(&self.dev)?,
            source,
            from,
            &target.chroma,
            Rect { x: 0, y: 0, w: w / 2, h: h / 2 },
            false,
        );
        for s in self.sprites.iter().filter(|s| direct && s.shows(self.out)) {
            let (sw, sh) = (s.image.w as i32, s.image.h as i32);
            let from = Window { origin: [-s.x, -s.y], ..Window::whole((s.image.w, s.image.h)) };
            let area = Rect { x: s.x, y: s.y, w: s.image.w, h: s.image.h };
            self.draw(self.ps.sprite_luma.get(&self.dev)?, &s.srv, from, &target.luma, area, true);
            // The chroma samples whose taps reach the sprite: a sample reads columns 2x - 1 to 2x + 1, rows 2y and 2y + 1.
            let (x, y) = ((s.x - 1).div_euclid(2), s.y.div_euclid(2));
            let (right, bottom) = ((s.x + sw).div_euclid(2), (s.y + sh - 1).div_euclid(2));
            let area = Rect { x, y, w: (right - x + 1) as u32, h: (bottom - y + 1) as u32 };
            self.draw(self.ps.sprite_chroma.get(&self.dev)?, &s.srv, from, &target.chroma, area, true);
        }
        unsafe {
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.Flush();
        }
        Ok(())
    }

    /// Makes the sprites match `layers`, uploading only the images that changed. True if anything differs.
    fn sync(&mut self, layers: &[&Layer]) -> Result<bool> {
        let mut changed = layers.len() != self.sprites.len();
        self.sprites.truncate(layers.len());
        for (i, layer) in layers.iter().enumerate() {
            let same = self.sprites.get(i).is_some_and(|s| Arc::ptr_eq(&s.image, &layer.image));
            if !same {
                self.upload(i, layer)?;
                changed = true;
            }
            let s = &mut self.sprites[i];
            changed |= (s.x, s.y) != (layer.x, layer.y);
            (s.x, s.y) = (layer.x, layer.y);
        }
        Ok(changed)
    }

    fn upload(&mut self, i: usize, layer: &Layer) -> Result<()> {
        let image = &layer.image;
        // A new texture for every picture, even of the same size: updating one in place made the AMD
        // driver hold about 14 MB more after a few seconds of a still screen (memprobe, 2026-12-21).
        let err = fail("Uploading a layer");
        let tex = texture(
            &self.dev,
            (image.w, image.h),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_BIND_SHADER_RESOURCE,
            Some(&image.data),
        )?;
        let mut srv = None;
        unsafe { self.dev.CreateShaderResourceView(&tex, None, Some(&mut srv)) }.map_err(err)?;
        let sprite = Sprite { image: image.clone(), x: layer.x, y: layer.y, srv: srv.expect("set on success") };
        match self.sprites.get_mut(i) {
            Some(slot) => *slot = sprite,
            None => self.sprites.push(sprite),
        }
        Ok(())
    }

    /// Shows only `view` of the screen from the next frame on, enlarged to fill the picture.
    pub fn set_view(&mut self, view: View) {
        self.scene_ok &= view == self.view;
        self.view = view;
    }

    fn draw_scene(&self, screen: &Screen) -> Result<()> {
        let scene = self.scene.as_ref().expect("render makes the scene first");
        if screen.size == self.out && !self.view.zoomed() {
            // Nothing to scale: a copy costs a fraction of a pass.
            let part = D3D11_BOX {
                left: screen.origin.0,
                top: screen.origin.1,
                front: 0,
                right: screen.last.0 + 1,
                bottom: screen.last.1 + 1,
                back: 1,
            };
            unsafe { self.ctx.CopySubresourceRegion(&scene.tex, 0, 0, 0, 0, &screen.tex, 0, Some(&part)) };
        } else {
            unsafe { self.ctx.ClearRenderTargetView(&scene.rtv, &[0.0, 0.0, 0.0, 1.0]) };
            let area = fit(screen.size, self.out);
            self.draw(self.ps.scale.get(&self.dev)?, screen.view(), self.crop(screen), &scene.rtv, area, false);
        }
        for s in self.sprites.iter().filter(|s| s.shows(self.out)) {
            let area = Rect { x: s.x, y: s.y, w: s.image.w, h: s.image.h };
            self.draw(
                self.ps.sprite.get(&self.dev)?,
                &s.srv,
                Window::whole((s.image.w, s.image.h)),
                &scene.rtv,
                area,
                true,
            );
        }
        Ok(())
    }

    /// The part of `screen` that the view shows.
    fn crop(&self, screen: &Screen) -> Window {
        let (mut window, v) = (Window::of(screen), self.view);
        if v.zoomed() {
            let (w, h) = (screen.size.0 as f32, screen.size.1 as f32);
            window.origin[0] += (v.x * w).round() as i32;
            window.origin[1] += (v.y * h).round() as i32;
            window.size = [((v.w * w).round() as i32).max(1), ((v.w * h).round() as i32).max(1)];
            window.last = [0, 1].map(|i| (window.origin[i] + window.size[i] - 1).min(window.last[i]));
        }
        window
    }

    /// Draws `pixel` over the part `area` of the render target; the rasteriser clips what lies outside it.
    fn draw(
        &self,
        pixel: &ID3D11PixelShader,
        src: &ID3D11ShaderResourceView,
        from: Window,
        dst: &ID3D11RenderTargetView,
        area: Rect,
        blend: bool,
    ) {
        let viewport = D3D11_VIEWPORT {
            TopLeftX: area.x as f32,
            TopLeftY: area.y as f32,
            Width: area.w as f32,
            Height: area.h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            // Unbinding the old target first: a texture may not be bound for reading and writing.
            self.ctx.OMSetRenderTargets(Some(&[Some(dst.clone())]), None);
            self.ctx.OMSetBlendState(if blend { Some(&self.over) } else { None }, None, u32::MAX);
            self.ctx.UpdateSubresource(&self.window, 0, None, (&raw const from).cast(), 0, 0);
            self.ctx.PSSetShaderResources(0, Some(&[Some(src.clone())]));
            self.ctx.PSSetShader(pixel, None);
            self.ctx.RSSetViewports(Some(&[viewport]));
            self.ctx.Draw(3, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
    };
    use windows::{
        Win32::Graphics::Direct3D::Fxc::{
            D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILER_STRIP_DEBUG_INFO, D3DCOMPILER_STRIP_REFLECTION_DATA,
            D3DCOMPILER_STRIP_TEST_BLOBS, D3DCompile, D3DStripShader,
        },
        core::{PCSTR, s},
    };

    fn compile(entry: PCSTR, target: PCSTR) -> Vec<u8> {
        let source = include_str!("shaders.hlsl");
        let (mut code, mut errors) = (None, None);
        let result = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                None,
                None,
                None,
                entry,
                target,
                D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        let bytes = |b: &windows::Win32::Graphics::Direct3D::ID3DBlob| unsafe {
            std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()).to_vec()
        };
        if let Err(e) = result {
            let log = errors.map(|b| String::from_utf8_lossy(&bytes(&b)).into_owned()).unwrap_or_default();
            panic!("compiling the shaders: {e}: {log}");
        }
        let code = bytes(&code.expect("D3DCompile returns code on success"));
        // Creating a shader needs none of the reflection, debug or test data.
        let strip =
            D3DCOMPILER_STRIP_REFLECTION_DATA.0 | D3DCOMPILER_STRIP_DEBUG_INFO.0 | D3DCOMPILER_STRIP_TEST_BLOBS.0;
        bytes(&unsafe { D3DStripShader(code.as_ptr().cast(), code.len(), strip as u32) }.unwrap())
    }

    #[test]
    fn the_shipped_bytecode_is_compiled_from_shaders_hlsl() {
        // The source is hashed instead of comparing bytecode: D3DCompile's output can differ between Windows versions.
        let hash = include_str!("shaders.hlsl")
            .bytes()
            .filter(|&b| b != b'\r')
            .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/platform/windows/video/shaders");
        let ps = s!("ps_5_0");
        let entries = [
            ("scale", s!("scale"), ps),
            ("sprite", s!("sprite"), ps),
            ("luma", s!("luma"), ps),
            ("chroma", s!("chroma"), ps),
            ("sprite_luma", s!("sprite_luma"), ps),
            ("sprite_chroma", s!("sprite_chroma"), ps),
            ("vs", s!("vs"), s!("vs_5_0")),
        ];
        let write = std::env::var_os("OPR_WRITE_SHADERS").is_some();
        for (name, entry, target) in entries {
            let (path, code) = (dir.join(format!("{name}.dxbc")), compile(entry, target));
            if write {
                std::fs::write(&path, &code).unwrap();
            }
            // Also catches a file written by hand or by another compiler setting.
            assert!(std::fs::read(&path).unwrap() == code, "{name}.dxbc is not what shaders.hlsl compiles to");
        }
        if write {
            std::fs::write(dir.join("source.hash"), format!("{hash:016x}\n")).unwrap();
        }
        let shipped = std::fs::read_to_string(dir.join("source.hash")).unwrap_or_default();
        assert_eq!(
            shipped.trim(),
            format!("{hash:016x}"),
            "shaders.hlsl changed: rewrite the bytecode with OPR_WRITE_SHADERS=1 cargo test -p opr-engine the_shipped_bytecode"
        );
    }

    #[test]
    fn picture_fits_centred_and_is_never_enlarged() {
        let rect = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(fit((1920, 1080), (1920, 1080)), rect(0, 0, 1920, 1080));
        assert_eq!(fit((3840, 2160), (1920, 1080)), rect(0, 0, 1920, 1080));
        // A window that shrank: kept at its size, centred.
        assert_eq!(fit((800, 600), (1920, 1080)), rect(560, 240, 800, 600));
        // A window that became taller: scaled down with bars left and right.
        assert_eq!(fit((1000, 2000), (1920, 1080)), rect(690, 0, 540, 1080));
        // Odd sizes still start on an even pixel, which keeps chroma aligned.
        assert_eq!(fit((801, 601), (1920, 1080)), rect(558, 238, 801, 601));
    }

    /// Renders `pixels` (B, G, R, A) of size `size` on WARP and returns the luma plane and the chroma plane.
    fn render(size: (u32, u32), pixels: &[u8], out: (u32, u32), layers: &[Layer]) -> (Vec<u8>, Vec<u8>) {
        render_part(size, pixels, (0, 0), size, out, layers, View::WHOLE)
    }

    /// As `render`, but the picture is the part of `pixels` of size `part` that starts at `origin`.
    fn render_part(
        size: (u32, u32),
        pixels: &[u8],
        origin: (u32, u32),
        part: (u32, u32),
        out: (u32, u32),
        layers: &[Layer],
        view: View,
    ) -> (Vec<u8>, Vec<u8>) {
        let gpu = Gpu::warp().expect("WARP exists on every Windows");
        let screen = screen(&gpu, size, pixels, origin, part);
        let target = Target::new(&gpu, out, None).expect("WARP renders to NV12");
        let mut composer = Composer::new(&gpu, out).unwrap();
        composer.set_view(view);
        composer.render(&screen, true, layers, &target).unwrap();
        planes(&gpu, &target, out)
    }

    /// The part of `pixels` of size `part` that starts at `origin`, as the GPU path's screen.
    fn screen(gpu: &Gpu, size: (u32, u32), pixels: &[u8], origin: (u32, u32), part: (u32, u32)) -> Screen {
        let tex =
            texture(&gpu.dev, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some(pixels)).unwrap();
        let mut srv = None;
        unsafe { gpu.dev.CreateShaderResourceView(&tex, None, Some(&mut srv)) }.unwrap();
        let last = (origin.0 + part.0 - 1, origin.1 + part.1 - 1);
        Screen { origin, last, ..Screen::whole(tex, srv, part) }
    }

    /// The luma plane and the chroma plane of `target`.
    fn planes(gpu: &Gpu, target: &Target, out: (u32, u32)) -> (Vec<u8>, Vec<u8>) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { target.tex.GetDesc(&mut desc) };
        (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        let mut staging = None;
        unsafe { gpu.dev.CreateTexture2D(&desc, None, Some(&mut staging)) }.unwrap();
        let staging = staging.unwrap();
        let (w, h) = (out.0 as usize, out.1 as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let rows = unsafe {
            gpu.ctx.CopyResource(&staging, &target.tex);
            gpu.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            let pitch = mapped.RowPitch as usize;
            let rows: Vec<Vec<u8>> = (0..h * 3 / 2)
                .map(|r| std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(r * pitch), w).to_vec())
                .collect();
            gpu.ctx.Unmap(&staging, 0);
            rows
        };
        (rows[..h].concat(), rows[h..].concat())
    }

    fn solid(w: u32, h: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
        [b, g, r, 255].repeat((w * h) as usize)
    }

    #[test]
    fn a_blank_screen_is_converted_without_a_scene() {
        // The scene is a full size texture; a recording that never scales or shows a layer never needs it.
        let (gpu, out) = (Gpu::warp().unwrap(), (64, 36));
        let blank = screen(&gpu, Screen::BLANK, &solid(1, 1, [0, 0, 0]), (0, 0), Screen::BLANK);
        let target = Target::new(&gpu, out, None).unwrap();
        let mut composer = Composer::new(&gpu, out).unwrap();
        composer.render(&blank, true, &[], &target).unwrap();
        assert!(composer.scene.is_none());
        let (luma, chroma) = planes(&gpu, &target, out);
        assert!(luma.iter().all(|&y| y == 16) && chroma.iter().all(|&c| c == 128), "black");
        let layer = Layer { image: Arc::new(Image { w: 8, h: 8, data: [0, 0, 255, 255].repeat(64) }), x: 0, y: 0 };
        composer.render(&blank, false, &[layer], &target).unwrap();
        assert!(composer.scene.is_none(), "a layer is blended without the scene");
        let (luma, _) = planes(&gpu, &target, out);
        assert!(luma[0].abs_diff(63) <= 1 && luma[64 * 20 + 40] == 16, "red layer on black");
    }

    #[test]
    fn a_layer_over_an_unscaled_screen_is_blended_into_the_planes_without_a_scene() {
        // The scene costs a full size texture; a camera bubble over the screen as it is needs none.
        // A half transparent orange layer at an odd place, hanging over the left edge, over a gradient.
        let (gpu, out) = (Gpu::warp().unwrap(), (64u32, 36u32));
        let pixels: Vec<u8> =
            (0..out.0 * out.1).flat_map(|i| [(i % 64 * 3) as u8, 90, (i / 64 * 6) as u8, 255]).collect();
        let (lw, lh, lx, ly) = (12u32, 10u32, -3i32, 7i32);
        let orange = [0u8, 64, 128, 128];
        let image = Image { w: lw, h: lh, data: orange.repeat((lw * lh) as usize) };
        let layer = Layer { image: Arc::new(image), x: lx, y: ly };
        let target = Target::new(&gpu, out, None).unwrap();
        let mut composer = Composer::new(&gpu, out).unwrap();
        composer.render(&screen(&gpu, out, &pixels, (0, 0), out), true, &[layer], &target).unwrap();
        assert!(composer.scene.is_none());
        let (luma, chroma) = planes(&gpu, &target, out);
        // The same picture blended on the CPU and converted as the CPU path converts it.
        let mut blended = pixels.clone();
        for (i, px) in blended.chunks_mut(4).enumerate() {
            let (x, y) = ((i % 64) as i32 - lx, (i / 64) as i32 - ly);
            if (0..lw as i32).contains(&x) && (0..lh as i32).contains(&y) {
                for (p, o) in px[..3].iter_mut().zip(orange) {
                    *p = (f32::from(o) + f32::from(*p) * (1.0 - 128.0 / 255.0)).round() as u8;
                }
            }
        }
        let (w, h) = (out.0 as usize, out.1 as usize);
        let (mut y, mut uv) = (vec![0; w * h], vec![0; w * h / 2]);
        crate::color::bgra_to_nv12(
            &blended,
            w * 4,
            (w, h),
            crate::color::Planes { y: &mut y, uv: &mut uv, stride: w },
            false,
        );
        let worst = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(p, q)| p.abs_diff(*q)).max().unwrap();
        let (dy, duv) = (worst(&luma, &y), worst(&chroma, &uv));
        assert!(dy <= 2 && duv <= 3, "luma off by {dy}, chroma by {duv}");
    }

    #[test]
    fn a_part_of_a_larger_texture_gives_the_picture_of_a_texture_of_its_own() {
        // A pool surface is read in place: the crop is an offset, not a copy.
        let (size, origin, part) = ((80u32, 60u32), (13u32, 7u32), (40u32, 30u32));
        let pixels: Vec<u8> = (0..size.0 * size.1)
            .flat_map(|i| [(i * 7) as u8, ((i * 13) >> 3) as u8, (i % size.0 * 5) as u8, 255])
            .collect();
        let cut: Vec<u8> = (origin.1..origin.1 + part.1)
            .flat_map(|y| {
                let start = ((y * size.0 + origin.0) * 4) as usize;
                pixels[start..start + part.0 as usize * 4].to_vec()
            })
            .collect();
        let layer = Layer { image: Arc::new(Image { w: 8, h: 8, data: [0, 0, 255, 255].repeat(64) }), x: 3, y: 5 };
        for (out, layers) in [(part, vec![]), (part, vec![layer.clone()]), ((24, 16), vec![]), ((24, 16), vec![layer])]
        {
            let whole = render(part, &cut, out, &layers);
            let inside = render_part(size, &pixels, origin, part, out, &layers, View::WHOLE);
            assert!(whole == inside, "{out:?}, {} layers", layers.len());
        }
    }

    #[test]
    fn colours_convert_to_bt709_limited_range() {
        // White, black, red and blue as an encoder of this standard writes them.
        for (rgb, yuv) in [
            ([255, 255, 255], [235, 128, 128]),
            ([0, 0, 0], [16, 128, 128]),
            ([255, 0, 0], [63, 102, 240]),
            ([0, 0, 255], [32, 240, 118]),
        ] {
            let (luma, chroma) = render((64, 64), &solid(64, 64, rgb), (64, 64), &[]);
            let got = [luma[64 * 20 + 20], chroma[64 * 10 + 20], chroma[64 * 10 + 21]];
            assert!(got.iter().zip(yuv).all(|(&g, e)| g.abs_diff(e) <= 1), "{rgb:?}: {got:?}, expected {yuv:?}");
        }
    }

    #[test]
    fn chroma_sits_on_the_even_column() {
        // H.264 without chroma_loc_info means type 0: a lone red column on black reaches the chroma sample
        // of its own even column with weight 2/4 and the samples next to it with 1/4; at the left edge
        // the missing neighbour repeats the first column. Red is Cb 102, Cr 240 against black's 128.
        for x in [0usize, 1, 20, 21, 63] {
            let pixels: Vec<u8> =
                (0..64 * 16).flat_map(|i| if i % 64 == x { [0, 0, 255, 255] } else { [0, 0, 0, 255] }).collect();
            let (_, chroma) = render((64, 16), &pixels, (64, 16), &[]);
            for k in 0..32usize {
                let quarters = [(2 * k).saturating_sub(1), 2 * k, 2 * k + 1]
                    .into_iter()
                    .zip([1.0, 2.0, 1.0])
                    .filter(|&(at, _)| at == x)
                    .map(|(_, w)| w)
                    .sum::<f32>();
                let got = (chroma[4 * 64 + 2 * k], chroma[4 * 64 + 2 * k + 1]);
                let want = (128.0 - 26.0 * quarters / 4.0, 128.0 + 112.0 * quarters / 4.0);
                assert!(
                    (f32::from(got.0) - want.0).abs() <= 2.0 && (f32::from(got.1) - want.1).abs() <= 2.0,
                    "column {x}, sample {k}: {got:?}, expected {want:?}"
                );
            }
        }
    }

    #[test]
    fn downscaling_averages_instead_of_skipping_pixels() {
        // A one pixel checkerboard is the worst case for text: one tap per output pixel would keep
        // either all the black or all the white.
        for factor in [2u32, 3] {
            let (w, h) = (64 * factor, 36 * factor);
            let board: Vec<u8> =
                (0..w * h).flat_map(|i| if (i % w + i / w) % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
            let (luma, _) = render((w, h), &board, (64, 36), &[]);
            let (lo, hi) = (luma.iter().min().unwrap(), luma.iter().max().unwrap());
            // Half white and half black is 126 in limited range. A block of an odd size holds one pixel
            // more of one colour, which is as close as any box filter gets.
            let slack = if factor % 2 == 0 { 3.0 } else { 219.0 / (2.0 * (factor * factor) as f32) + 1.5 };
            assert!(f32::from(*lo) >= 126.0 - slack && f32::from(*hi) <= 126.0 + slack, "factor {factor}: {lo}..{hi}");
        }
    }

    #[test]
    fn a_zoomed_view_fills_the_picture_with_its_part() {
        // Four quadrants; the view is the bottom-right one, of a part that starts inside a larger texture.
        let (size, origin, part) = ((80u32, 70u32), (10u32, 4u32), (64u32, 64u32));
        let blue = [40, 60, 200];
        let pixels: Vec<u8> = (0..size.0 * size.1)
            .flat_map(|i| {
                let (x, y) = (i % size.0, i / size.0);
                let br = x >= origin.0 + part.0 / 2 && y >= origin.1 + part.1 / 2;
                let [r, g, b] = if br { blue } else { [250, 250, 250] };
                [b, g, r, 255]
            })
            .collect();
        let view = View { x: 0.5, y: 0.5, w: 0.5 };
        let (zoomed, _) = render_part(size, &pixels, origin, part, part, &[], view);
        let (solid_blue, _) = render(part, &solid(part.0, part.1, blue), part, &[]);
        assert!(
            zoomed.iter().zip(&solid_blue).all(|(a, b)| a.abs_diff(*b) <= 1),
            "only the bottom-right quadrant shows"
        );
        let (whole, _) = render_part(size, &pixels, origin, part, part, &[], View::WHOLE);
        assert!(whole[0].abs_diff(solid_blue[0]) > 50, "without zoom the top-left is white");
    }

    #[test]
    fn a_zoomed_view_keeps_the_detail_of_the_capture() {
        // One pixel stripes on a capture twice the size of the output, zoomed twice: the view is cut from the
        // capture and scaled once. A view cut from the already shrunk picture would be flat grey.
        let (size, out) = ((256u32, 144u32), (128u32, 72u32));
        let stripes: Vec<u8> =
            (0..size.0 * size.1).flat_map(|i| if i % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
        let contrast = |luma: Vec<u8>| luma.iter().max().unwrap() - luma.iter().min().unwrap();
        let shrunk = contrast(render(size, &stripes, out, &[]).0);
        assert!(shrunk < 10, "a box filter averages the stripes away: {shrunk}");
        let view = View { x: 0.25, y: 0.25, w: 0.5 };
        let zoomed = contrast(render_part(size, &stripes, (0, 0), size, out, &[], view).0);
        assert!(zoomed >= 200, "the zoomed stripes keep their contrast: {zoomed}");
    }

    #[test]
    fn a_narrow_picture_gets_black_bars_and_a_layer_may_hang_over_the_edge() {
        let red =
            Layer { image: Arc::new(Image { w: 40, h: 40, data: [0, 0, 255, 255].repeat(1600) }), x: -20, y: -20 };
        let (luma, chroma) = render((100, 360), &solid(100, 360, [255, 255, 255]), (640, 360), &[red]);
        let luma_at = |x: usize, y: usize| luma[y * 640 + x];
        let chroma_at = |x: usize, y: usize| (chroma[y / 2 * 640 + x / 2 * 2], chroma[y / 2 * 640 + x / 2 * 2 + 1]);
        // The picture stays 100 wide and stands in the middle, from x = 270.
        assert_eq!((luma_at(100, 200), chroma_at(100, 200)), (16, (128, 128)), "left bar");
        assert_eq!((luma_at(600, 200), chroma_at(600, 200)), (16, (128, 128)), "right bar");
        assert_eq!(luma_at(320, 200), 235, "picture");
        assert!(luma_at(10, 10).abs_diff(63) <= 1, "layer over the corner");
        assert_eq!(luma_at(30, 10), 16, "bar again after the layer");
    }
}
