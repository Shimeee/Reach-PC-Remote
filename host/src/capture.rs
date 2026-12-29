//! Screen capture through DXGI Desktop Duplication, which (unlike
//! Windows.Graphics.Capture) also sees the secure desktop when run as SYSTEM.

use anyhow::{anyhow, Context, Result};
use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

/// The GPU everything happens on, and the newest picture of the screen.
pub struct Picture {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub latest: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
}

impl Picture {
    fn new(adapter: Option<&IDXGIAdapter1>, size: impl FnOnce(&ID3D11Device) -> Result<(u32, u32)>) -> Result<Self> {
        unsafe {
            let mut device = None;
            let mut context = None;
            let base: Option<IDXGIAdapter> = adapter.map(|a| a.cast()).transpose()?;
            D3D11CreateDevice(
                base.as_ref(),
                if base.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE },
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("D3D11CreateDevice")?;
            let device: ID3D11Device = device.ok_or_else(|| anyhow!("no D3D11 device"))?;
            let context: ID3D11DeviceContext = context.ok_or_else(|| anyhow!("no D3D11 context"))?;
            // The encoder uses the same device from its own threads.
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (width, height) = size(&device)?;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                ..Default::default()
            };
            let mut latest = None;
            device.CreateTexture2D(&desc, None, Some(&mut latest))?;
            let latest = latest.ok_or_else(|| anyhow!("no texture"))?;
            Ok(Picture { device, context, latest, width, height })
        }
    }

    /// A made-up screen for tests, so they never show the real one.
    pub fn blank() -> Result<Self> {
        Self::new(None, |_| Ok((1920, 1080)))
    }

    pub fn paint(&self, bgra: &[u8]) {
        assert_eq!(bgra.len(), (self.width * self.height * 4) as usize);
        unsafe {
            self.context.UpdateSubresource(&self.latest, 0, None, bgra.as_ptr() as *const _, self.width * 4, 0)
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
pub struct Pointer {
    /// Top left corner of the pointer picture, in screen pixels.
    pub x: i32,
    pub y: i32,
    pub visible: bool,
}

/// The pointer picture as RGBA. Windows does not draw the pointer into the screen.
pub struct Shape {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
pub struct Change {
    pub picture: bool,
    pub pointer: Option<Pointer>,
    pub shape: Option<Shape>,
}

pub struct Capturer {
    pub picture: Picture,
    dupl: IDXGIOutputDuplication,
}

impl Capturer {
    /// Duplicates the primary monitor, using the GPU that owns it.
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let (adapter, output) = primary_output(&factory)?;
            let mut dupl = None;
            let picture = Picture::new(Some(&adapter), |device| {
                let d = output.cast::<IDXGIOutput1>()?.DuplicateOutput(device).context("DuplicateOutput")?;
                let mode = d.GetDesc().ModeDesc;
                dupl = Some(d);
                Ok((mode.Width, mode.Height))
            })?;
            Ok(Capturer { picture, dupl: dupl.ok_or_else(|| anyhow!("no duplication"))? })
        }
    }

    /// Waits for something new. An error means "build a new Capturer".
    pub fn poll(&mut self, timeout_ms: u32) -> Result<Change> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match self.dupl.AcquireNextFrame(timeout_ms, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Change::default()),
                Err(e) => return Err(e).context("AcquireNextFrame"),
            }
            let r = self.read(&info, res);
            let _ = self.dupl.ReleaseFrame();
            r
        }
    }

    unsafe fn read(&self, info: &DXGI_OUTDUPL_FRAME_INFO, res: Option<IDXGIResource>) -> Result<Change> {
        let mut c = Change::default();
        // LastPresentTime 0: only the pointer changed, the picture is not valid.
        if let (Some(res), true) = (res, info.LastPresentTime != 0) {
            let tex: ID3D11Texture2D = res.cast()?;
            self.picture.context.CopyResource(&self.picture.latest, &tex);
            c.picture = true;
        }
        if info.LastMouseUpdateTime != 0 {
            let p = info.PointerPosition;
            c.pointer = Some(Pointer { x: p.Position.x, y: p.Position.y, visible: p.Visible.as_bool() });
        }
        if info.PointerShapeBufferSize > 0 {
            let mut buf = vec![0u8; info.PointerShapeBufferSize as usize];
            let mut need = 0;
            let mut shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
            self.dupl.GetFramePointerShape(buf.len() as u32, buf.as_mut_ptr() as *mut _, &mut need, &mut shape)?;
            c.shape = convert(&shape, &buf);
        }
        Ok(c)
    }
}

/// Windows has three pointer formats; the phone gets one.
fn convert(s: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, buf: &[u8]) -> Option<Shape> {
    let kind = DXGI_OUTDUPL_POINTER_SHAPE_TYPE(s.Type as i32);
    let mono = kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME;
    let (w, pitch) = (s.Width as usize, s.Pitch as usize);
    // A monochrome pointer is two masks on top of each other.
    let h = if mono { s.Height as usize / 2 } else { s.Height as usize };
    if w == 0 || h == 0 || w > 512 || h > 512 || buf.len() < pitch * s.Height as usize {
        return None;
    }
    let mut out = vec![0u8; w * h * 4];
    let mut inverted = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let px = &mut out[i * 4..i * 4 + 4];
            if mono {
                let bit = |row: usize| buf[row * pitch + x / 8] >> (7 - x % 8) & 1 == 1;
                match (bit(y), bit(y + h)) {
                    (false, false) => px.copy_from_slice(&[0, 0, 0, 255]),
                    (false, true) => px.copy_from_slice(&[255; 4]),
                    (true, false) => {}
                    (true, true) => inverted[i] = true,
                }
            } else {
                let b = &buf[y * pitch + x * 4..][..4];
                let masked = kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR;
                if masked && b[3] != 0 {
                    inverted[i] = b[0] != 0 || b[1] != 0 || b[2] != 0;
                } else {
                    px.copy_from_slice(&[b[2], b[1], b[0], if masked { 255 } else { b[3] }]);
                }
            }
        }
    }
    // Pixels that invert the screen (the text pointer) cannot be sent as a color:
    // black with a white edge is visible on any background.
    for i in 0..w * h {
        if !inverted[i] {
            continue;
        }
        out[i * 4..i * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
            if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                continue;
            }
            let n = ny as usize * w + nx as usize;
            if !inverted[n] && out[n * 4 + 3] == 0 {
                out[n * 4..n * 4 + 4].copy_from_slice(&[255; 4]);
            }
        }
    }
    Some(Shape { width: w as u16, height: h as u16, rgba: out })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_pointer_gets_a_visible_edge() {
        // 8x3, one inverting pixel in the middle row at x = 3.
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO { Type: 1, Width: 8, Height: 6, Pitch: 1, ..Default::default() };
        let s = convert(&info, &[0xFF, 0xFF, 0xFF, 0, 0b0001_0000, 0]).unwrap();
        let px = |x: usize, y: usize| &s.rgba[(y * 8 + x) * 4..][..4];
        assert_eq!((s.width, s.height), (8, 3));
        assert_eq!(px(3, 1), [0, 0, 0, 255]);
        assert_eq!(px(2, 1), [255; 4]);
        assert_eq!(px(3, 0), [255; 4]);
        assert_eq!(px(0, 0), [0; 4]);
        assert!(convert(&info, &[0; 3]).is_none());
    }
}
