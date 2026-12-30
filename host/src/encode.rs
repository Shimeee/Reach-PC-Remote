//! H.264 on the graphics card through Media Foundation, with Microsoft's
//! software encoder as the fallback. The picture is converted and scaled on the
//! GPU and never passes through normal memory.

use std::mem::ManuallyDrop;
use std::sync::Once;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use windows::core::{Interface, GUID};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;

use crate::capture::Picture;

pub struct Packet {
    pub key: bool,
    pub data: Vec<u8>,
}

pub struct Encoder {
    mft: IMFTransform,
    codec: Option<ICodecAPI>,
    /// Hardware encoders work through events, the software one does not.
    events: Option<IMFMediaEventGenerator>,
    wants: u32,
    scaler: Scaler,
    count: i64,
    frame_time: i64,
    pub name: String,
}

pub fn start_up() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    });
}

impl Encoder {
    pub fn new(p: &Picture, size: (u32, u32), fps: u32, kbps: u32) -> Result<Self> {
        start_up();
        unsafe {
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.ok_or_else(|| anyhow!("no device manager"))?;
            manager.ResetDevice(&p.device, token)?;

            let mut last = anyhow!("Windows has no H.264 encoder");
            // With two graphics cards, the encoder of the other one refuses our
            // device, and the next in the list is tried.
            for hardware in [true, false] {
                for activate in list(hardware)? {
                    let r = open(&activate, hardware.then_some(&manager), size, fps, kbps);
                    match r {
                        Ok((mft, codec)) => {
                            let events = hardware.then(|| mft.cast()).transpose()?;
                            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
                            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
                            return Ok(Encoder {
                                mft,
                                codec,
                                events,
                                wants: 0,
                                scaler: Scaler::new(p, size)?,
                                count: 0,
                                frame_time: 10_000_000 / fps as i64,
                                name: name(&activate),
                            });
                        }
                        Err(e) => last = e.context(name(&activate)),
                    }
                }
            }
            Err(last)
        }
    }

    pub fn set_kbps(&self, kbps: u32) {
        if let Some(c) = &self.codec {
            unsafe {
                let _ = c.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(kbps * 1000));
            }
        }
    }

    /// Encodes the newest picture. Usually returns one packet; an encoder that
    /// holds a frame back returns it with the next call.
    pub fn encode(&mut self, p: &Picture, key: bool) -> Result<Vec<Packet>> {
        unsafe {
            let mut out = Vec::new();
            if self.events.is_some() {
                let limit = Instant::now() + Duration::from_millis(500);
                while self.wants == 0 {
                    self.pump(&mut out)?;
                    if Instant::now() > limit {
                        bail!("the encoder is stuck");
                    }
                    if self.wants == 0 {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            if key {
                if let Some(c) = &self.codec {
                    let _ = c.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
                }
            }
            let tex = self.scaler.run(p)?;
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.count * self.frame_time)?;
            sample.SetSampleDuration(self.frame_time)?;
            self.count += 1;
            self.mft.ProcessInput(0, &sample, 0).context("ProcessInput")?;

            if self.events.is_some() {
                self.wants -= 1;
                let limit = Instant::now() + Duration::from_millis(40);
                let had = out.len();
                while out.len() == had && Instant::now() < limit {
                    self.pump(&mut out)?;
                    if out.len() == had {
                        std::thread::sleep(Duration::from_micros(500));
                    }
                }
            } else {
                while let Some(x) = self.take()? {
                    out.push(x);
                }
            }
            Ok(out)
        }
    }

    unsafe fn pump(&mut self, out: &mut Vec<Packet>) -> Result<()> {
        let Some(events) = self.events.clone() else { return Ok(()) };
        loop {
            let e = match events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e).context("encoder event"),
            };
            let kind = MF_EVENT_TYPE(e.GetType()? as i32);
            if kind == METransformNeedInput {
                self.wants += 1;
            } else if kind == METransformHaveOutput {
                out.extend(self.take()?);
            } else if kind == MEError {
                e.GetStatus()?.ok().context("encoder")?;
            }
        }
    }

    unsafe fn take(&mut self) -> Result<Option<Packet>> {
        loop {
            let info = self.mft.GetOutputStreamInfo(0)?;
            let own = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32
                == 0;
            let sample = if own {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 20))?)?;
                Some(s)
            } else {
                None
            };
            let mut d = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(sample), ..Default::default() }];
            let mut status = 0;
            let r = self.mft.ProcessOutput(0, &mut d, &mut status);
            let sample = ManuallyDrop::take(&mut d[0].pSample);
            drop(ManuallyDrop::take(&mut d[0].pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let t = self.mft.GetOutputAvailableType(0, 0)?;
                    self.mft.SetOutputType(0, &t, 0)?;
                    if self.events.is_some() {
                        return Ok(None); // it announces the output again
                    }
                    continue;
                }
                Err(e) => return Err(e).context("ProcessOutput"),
            }
            let Some(sample) = sample else { return Ok(None) };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0;
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            let mut data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
            buffer.Unlock()?;
            let kinds = nal_kinds(&data);
            let key = kinds.contains(&5);
            if key && !kinds.contains(&7) {
                // The phone cannot start without the stream header in front.
                let mut head = self.header()?;
                head.append(&mut data);
                data = head;
            }
            return Ok(Some(Packet { key, data }));
        }
    }

    unsafe fn header(&self) -> Result<Vec<u8>> {
        let t = self.mft.GetOutputCurrentType(0)?;
        let mut v = vec![0u8; t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)? as usize];
        t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut v, None)?;
        Ok(v)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            // Hardware encoders keep GPU sessions open until told to shut down.
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}

/// The kinds of the units in an H.264 stream: 7 = header, 5 = key frame, 1 = change.
pub fn nal_kinds(d: &[u8]) -> Vec<u8> {
    d.windows(4).filter(|w| w[..3] == [0, 0, 1]).map(|w| w[3] & 31).collect()
}

unsafe fn list(hardware: bool) -> Result<Vec<IMFActivate>> {
    let kind = |sub: GUID| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: sub };
    let flags = if hardware { MFT_ENUM_FLAG_HARDWARE } else { MFT_ENUM_FLAG_SYNCMFT };
    let mut found = std::ptr::null_mut();
    let mut n = 0;
    MFTEnumEx(
        MFT_CATEGORY_VIDEO_ENCODER,
        flags | MFT_ENUM_FLAG_SORTANDFILTER,
        Some(&kind(MFVideoFormat_NV12)),
        Some(&kind(MFVideoFormat_H264)),
        &mut found,
        &mut n,
    )?;
    let mut out = Vec::new();
    for i in 0..n as usize {
        out.extend(std::ptr::read(found.add(i)));
    }
    CoTaskMemFree(Some(found as *const _));
    Ok(out)
}

unsafe fn name(a: &IMFActivate) -> String {
    let mut b = [0u16; 128];
    let mut n = 0;
    match a.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut b, Some(&mut n)) {
        Ok(()) => String::from_utf16_lossy(&b[..n as usize]),
        Err(_) => "encoder".into(),
    }
}

unsafe fn open(
    activate: &IMFActivate,
    manager: Option<&IMFDXGIDeviceManager>,
    (w, h): (u32, u32),
    fps: u32,
    kbps: u32,
) -> Result<(IMFTransform, Option<ICodecAPI>)> {
    let mft: IMFTransform = activate.ActivateObject()?;
    if let Some(m) = manager {
        let a = mft.GetAttributes()?;
        a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let _ = a.SetUINT32(&MF_LOW_LATENCY, 1);
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, m.as_raw() as usize).context("other GPU")?;
    }
    let codec: Option<ICodecAPI> = mft.cast().ok();
    if let Some(c) = &codec {
        // Not every encoder knows every setting; none is worth failing for.
        for (id, v) in [
            (&CODECAPI_AVLowLatencyMode, VARIANT::from(true)),
            (&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32)),
            (&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(kbps * 1000)),
            (&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32)),
            // Key frames come when a phone asks for one, not on a timer.
            (&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps * 600)),
        ] {
            let _ = c.SetValue(id, &v);
        }
    }
    let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
    let typed = |sub: &GUID| -> Result<IMFMediaType> {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    };
    let out = typed(&MFVideoFormat_H264)?;
    out.SetUINT32(&MF_MT_AVG_BITRATE, kbps * 1000)?;
    out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
    mft.SetOutputType(0, &out, 0).context("output type")?;
    mft.SetInputType(0, &typed(&MFVideoFormat_NV12)?, 0).context("input type")?;
    Ok((mft, codec))
}

/// Turns the BGRA screen into the NV12 picture the encoder wants, on the GPU.
struct Scaler {
    video: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
    // The encoder may still be reading the previous ones.
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

impl Scaler {
    fn new(p: &Picture, (w, h): (u32, u32)) -> Result<Self> {
        unsafe {
            let device: ID3D11VideoDevice = p.device.cast()?;
            let video: ID3D11VideoContext = p.context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: p.width,
                InputHeight: p.height,
                OutputFrameRate: rate,
                OutputWidth: w,
                OutputHeight: h,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let kinds = device.CreateVideoProcessorEnumerator(&content)?;
            let processor = device.CreateVideoProcessor(&kinds, 0)?;
            let mut input = None;
            let d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            device.CreateVideoProcessorInputView(&p.latest, &kinds, &d, Some(&mut input))?;
            let mut ring = Vec::new();
            for _ in 0..4 {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                };
                let mut tex = None;
                p.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
                let tex: ID3D11Texture2D = tex.ok_or_else(|| anyhow!("no NV12 texture"))?;
                let mut view = None;
                let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                device.CreateVideoProcessorOutputView(&tex, &kinds, &d, Some(&mut view))?;
                ring.push((tex, view.ok_or_else(|| anyhow!("no output view"))?));
            }
            video.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // "Improvements" by the driver would only blur text.
            video.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let all = RECT { left: 0, top: 0, right: p.width as i32, bottom: p.height as i32 };
            video.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&all));
            let v1: ID3D11VideoContext1 = video.cast()?;
            v1.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            v1.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            Ok(Scaler { video, processor, input: input.ok_or_else(|| anyhow!("no input view"))?, ring, next: 0 })
        }
    }

    unsafe fn run(&mut self, _: &Picture) -> Result<&ID3D11Texture2D> {
        self.next = (self.next + 1) % self.ring.len();
        let (tex, view) = &self.ring[self.next];
        let mut stream = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(self.input.clone())),
            ..Default::default()
        }];
        let r = self.video.VideoProcessorBlt(&self.processor, view, 0, &stream);
        ManuallyDrop::drop(&mut stream[0].pInputSurface);
        r.context("convert")?;
        Ok(tex)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Capturer;

    /// Uses the real monitor, so it only runs when asked: cargo test -- --ignored
    /// Nothing of the picture is kept or shown, only sizes and times.
    #[test]
    #[ignore]
    fn the_real_screen_encodes() {
        let mut c = Capturer::new().unwrap();
        while !c.poll(1000).unwrap().picture {}
        let size = (c.picture.width & !1, c.picture.height & !1);
        let mut e = Encoder::new(&c.picture, size, 60, 16_000).unwrap();
        let (mut packets, mut times) = (Vec::new(), Vec::new());
        for i in 0..180 {
            let _ = c.poll(8).unwrap();
            let t = Instant::now();
            packets.extend(e.encode(&c.picture, i == 0).unwrap());
            times.push(t.elapsed());
        }
        times.sort();
        println!(
            "{size:?} {} packets={} first={} median={:?} p95={:?} worst={:?}",
            e.name, packets.len(), packets[0].data.len(), times[90], times[171], times[179]
        );
        assert!(packets[0].key && packets.len() >= 178);
    }

    /// How long the first picture takes after the screen stood still.
    #[test]
    #[ignore]
    fn wakes_up_quickly() {
        let p = Picture::blank().unwrap();
        let mut e = Encoder::new(&p, (1920, 1080), 60, 16_000).unwrap();
        for pause in [0, 100, 300, 600, 900, 2000, 5000] {
            for _ in 0..60 {
                e.encode(&p, false).unwrap();
                std::thread::sleep(Duration::from_millis(12));
            }
            std::thread::sleep(Duration::from_millis(pause));
            let t: Vec<_> = (0..6)
                .map(|_| {
                    let t = Instant::now();
                    let n = e.encode(&p, false).unwrap().len();
                    (t.elapsed().as_millis(), n)
                })
                .collect();
            println!("after {pause} ms: (ms, packets) {t:?}");
        }
    }
}
