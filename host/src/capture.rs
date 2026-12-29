//! Screen capture through DXGI Desktop Duplication, which (unlike
//! Windows.Graphics.Capture) also sees the secure desktop when run as SYSTEM.

use anyhow::{anyhow, Context, Result};
use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;

pub struct Capturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dupl: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    pub adapter: String,
    pub width: u32,
    pub height: u32,
}

impl Capturer {
    /// Duplicates the primary monitor, using the GPU that owns it.
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let (adapter, output) = primary_output(&factory)?;
            let desc = adapter.GetDesc1()?;
            let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(0);

            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("D3D11CreateDevice")?;
            let device = device.ok_or_else(|| anyhow!("no D3D11 device"))?;
            let dupl = output
                .cast::<IDXGIOutput1>()?
                .DuplicateOutput(&device)
                .context("DuplicateOutput")?;
            let mode = dupl.GetDesc().ModeDesc;
            Ok(Capturer {
                device,
                context: context.ok_or_else(|| anyhow!("no D3D11 context"))?,
                dupl,
                staging: None,
                adapter: String::from_utf16_lossy(&desc.Description[..len]),
                width: mode.Width,
                height: mode.Height,
            })
        }
    }

    /// Waits for the next frame and hands its BGRA bytes and row pitch to `f`.
    /// `Ok(None)` means nothing changed; an error means "build a new Capturer".
    pub fn read<T>(
        &mut self,
        timeout_ms: u32,
        f: impl FnOnce(&[u8], usize) -> T,
    ) -> Result<Option<T>> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match self.dupl.AcquireNextFrame(timeout_ms, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) => return Err(e).context("AcquireNextFrame"),
            }
            // LastPresentTime 0: only the mouse moved, the picture is not valid.
            let out = match res {
                Some(res) if info.LastPresentTime != 0 => self.copy_out(&res, f).map(Some),
                _ => Ok(None),
            };
            let _ = self.dupl.ReleaseFrame();
            out
        }
    }

    unsafe fn copy_out<T>(
        &mut self,
        res: &IDXGIResource,
        f: impl FnOnce(&[u8], usize) -> T,
    ) -> Result<T> {
        let tex: ID3D11Texture2D = res.cast()?;
        if self.staging.is_none() {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.MiscFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut s = None;
            self.device.CreateTexture2D(&d, None, Some(&mut s))?;
            self.staging = s;
        }
        let staging = self.staging.as_ref().ok_or_else(|| anyhow!("no staging texture"))?;
        self.context.CopyResource(staging, &tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let pitch = map.RowPitch as usize;
        let bytes =
            std::slice::from_raw_parts(map.pData as *const u8, pitch * self.height as usize);
        let out = f(bytes, pitch);
        self.context.Unmap(staging, 0);
        Ok(out)
    }
}

unsafe fn primary_output(factory: &IDXGIFactory1) -> Result<(IDXGIAdapter1, IDXGIOutput)> {
    let mut fallback = None;
    let mut a = 0;
    while let Ok(adapter) = factory.EnumAdapters1(a) {
        a += 1;
        let mut o = 0;
        while let Ok(output) = adapter.EnumOutputs(o) {
            o += 1;
            let d = output.GetDesc()?;
            if !d.AttachedToDesktop.as_bool() {
                continue;
            }
            let r = d.DesktopCoordinates;
            if r.left == 0 && r.top == 0 {
                return Ok((adapter, output));
            }
            fallback.get_or_insert((adapter.clone(), output));
        }
    }
    fallback.ok_or_else(|| anyhow!("no monitor is attached"))
}
