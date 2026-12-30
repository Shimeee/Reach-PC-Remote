//! Sound for slow lines: AAC at 96 kbit/s, made by the encoder that is part of
//! Windows. 48 kHz stereo; each packet is one plain AAC-LC frame of 1024 samples.

use anyhow::{Context, Result};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use crate::encode::start_up;

const RATE: u32 = 48_000;
/// The lowest the encoder offers for stereo.
const BYTES_PER_SECOND: u32 = 12_000;

pub struct Encoder {
    codec: IMFTransform,
    /// Position in units of 100 ns; made up, so that a pause leaves no gap.
    at: i64,
}

impl Encoder {
    pub fn new() -> Result<Self> {
        start_up();
        unsafe {
            let codec: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_ALL)?;
            let make = |sub, bytes: u32| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Ok(t)
            };
            let plain = make(MFAudioFormat_PCM, RATE * 4)?;
            plain.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            codec.SetInputType(0, &plain, 0).context("AAC input")?;
            let packed = make(MFAudioFormat_AAC, BYTES_PER_SECOND)?;
            packed.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            codec.SetOutputType(0, &packed, 0).context("AAC output")?;
            codec.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Encoder { codec, at: 0 })
        }
    }

    /// Takes 16-bit stereo and returns the packets that became ready.
    pub fn encode(&mut self, pcm: &[u8]) -> Result<Vec<Vec<u8>>> {
        unsafe {
            let sample = sample(pcm.len() as u32)?;
            let buffer = sample.GetBufferByIndex(0)?;
            let mut p = std::ptr::null_mut();
            buffer.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr(), p, pcm.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(pcm.len() as u32)?;
            let long = pcm.len() as i64 / 4 * 10_000_000 / RATE as i64;
            sample.SetSampleTime(self.at)?;
            sample.SetSampleDuration(long)?;
            self.at += long;
            self.codec.ProcessInput(0, &sample, 0)?;
            let mut out = Vec::new();
            while let Some(b) = self.take()? {
                out.push(b);
            }
            Ok(out)
        }
    }

    unsafe fn take(&self) -> Result<Option<Vec<u8>>> {
        let need = self.codec.GetOutputStreamInfo(0)?.cbSize.max(8192);
        let mut out = [MFT_OUTPUT_DATA_BUFFER {
            pSample: std::mem::ManuallyDrop::new(Some(sample(need)?)),
            ..Default::default()
        }];
        let mut status = 0;
        let r = self.codec.ProcessOutput(0, &mut out, &mut status);
        let [o] = out;
        let sample = std::mem::ManuallyDrop::into_inner(o.pSample);
        drop(std::mem::ManuallyDrop::into_inner(o.pEvents));
        match r {
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            r => r?,
        }
        let buffer = sample.context("no sample")?.ConvertToContiguousBuffer()?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut p, None, Some(&mut n))?;
        let b = std::slice::from_raw_parts(p, n as usize).to_vec();
        buffer.Unlock()?;
        Ok(Some(b))
    }
}

fn sample(size: u32) -> Result<IMFSample> {
    unsafe {
        let s = MFCreateSample()?;
        s.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    #[test]
    fn two_seconds_become_about_24_kilobytes() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut e = Encoder::new().unwrap();
        let mut n = 0u32;
        let mut packets = 0;
        let mut bytes = 0;
        for _ in 0..200 {
            let mut pcm = Vec::new();
            for _ in 0..480 {
                // Noise, so that there is something to spend the bytes on.
                n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let v = ((n >> 18) as i16 - 8192).to_le_bytes();
                pcm.extend([v, v].concat());
            }
            for p in e.encode(&pcm).unwrap() {
                packets += 1;
                bytes += p.len();
            }
        }
        // 96,000 samples are 93.75 packets; the encoder holds one or two back.
        assert!((90..=94).contains(&packets), "{packets} packets");
        assert!((18_000..30_000).contains(&bytes), "{bytes} bytes");
    }
}
