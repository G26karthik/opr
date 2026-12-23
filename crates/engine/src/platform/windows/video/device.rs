//! Direct3D 11 devices, and which adapter and monitor show a display or a window.

use crate::{Error, Result};
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND, LUID},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::*,
            Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
        },
    },
    core::Interface,
};

pub(super) fn fail(context: &'static str) -> impl Fn(windows::core::Error) -> Error {
    move |e| Error::platform(context, e)
}

fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(text.split(|&c| c == 0).next().unwrap_or_default())
}

/// A Direct3D device with its immediate context.
pub(super) struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub name: String,
    /// PCI vendor id of the adapter.
    pub vendor: u32,
    /// `None` for WARP, the CPU renderer.
    pub luid: Option<LUID>,
}

impl Gpu {
    pub fn on(adapter: &IDXGIAdapter1) -> Result<Self> {
        let err = fail("Reading the graphics adapter");
        let desc = unsafe { adapter.GetDesc1() }.map_err(&err)?;
        // VIDEO_SUPPORT lets the hardware encoder share the device.
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let adapter = adapter.cast::<IDXGIAdapter>().map_err(err)?;
        let (dev, ctx) = create(Some(&adapter), D3D_DRIVER_TYPE_UNKNOWN, flags)?;
        Ok(Self { dev, ctx, name: wide(&desc.Description), vendor: desc.VendorId, luid: Some(desc.AdapterLuid) })
    }

    /// WARP has no video support, so the device gets none.
    pub fn warp() -> Result<Self> {
        let (dev, ctx) = create(None, D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
        Ok(Self { dev, ctx, name: "WARP".into(), vendor: 0, luid: None })
    }
}

impl Drop for Gpu {
    /// Drivers keep internal buffers for the frames to come; Trim hands them back. On an integrated GPU they are
    /// process memory: the AMD driver kept about 47 MB after a recording without it (memprobe, 2026-12-23).
    fn drop(&mut self) {
        unsafe { self.ctx.ClearState() };
        if let Ok(dxgi) = self.dev.cast::<IDXGIDevice3>() {
            unsafe { dxgi.Trim() };
        }
    }
}

fn create(
    adapter: Option<&IDXGIAdapter>,
    driver: D3D_DRIVER_TYPE,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let fail = fail("Creating the Direct3D device");
    let (mut dev, mut ctx) = (None, None);
    let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    unsafe {
        D3D11CreateDevice(
            adapter,
            driver,
            HMODULE::default(),
            flags,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )
    }
    .map_err(&fail)?;
    let (dev, ctx) = (dev.expect("set on success"), ctx.expect("set on success"));
    // The capture and the encoder use the device from their own threads.
    let guard = dev.cast::<ID3D11Multithread>().map_err(fail)?;
    let _ = unsafe { guard.SetMultithreadProtected(true) };
    Ok((dev, ctx))
}

/// A monitor and the adapter that drives it.
pub(super) struct Output {
    pub adapter: IDXGIAdapter1,
    pub monitor: HMONITOR,
    /// The GDI device name, such as `\\.\DISPLAY1`; the display id.
    pub name: String,
}

pub(super) fn outputs() -> Result<Vec<Output>> {
    let fail = fail("Listing the displays");
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(&fail)?;
    let mut found = Vec::new();
    for adapter in (0..).map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok()) {
        for output in (0..).map_while(|i| unsafe { adapter.EnumOutputs(i) }.ok()) {
            let desc = unsafe { output.GetDesc() }.map_err(&fail)?;
            found.push(Output { adapter: adapter.clone(), monitor: desc.Monitor, name: wide(&desc.DeviceName) });
        }
    }
    Ok(found)
}

pub(super) fn display(id: &str) -> Result<Output> {
    outputs()?.into_iter().find(|o| o.name == id).ok_or(Error::SourceClosed)
}

/// The display that shows most of a window.
pub(super) fn display_of(window: HWND) -> Result<Output> {
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    outputs()?.into_iter().find(|o| o.monitor == monitor).ok_or(Error::SourceClosed)
}
