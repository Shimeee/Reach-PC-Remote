//! What the PC is playing, as plain 16-bit stereo at 48 kHz (1.5 Mbit/s), and
//! the PC's own volume.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::{json, Value};
use tokio::sync::mpsc::{channel, error::TrySendError, Receiver, Sender};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::*;

use crate::net::{frame, LOG};
use crate::util::log;

const KIND_SOUND: u8 = 20;
const RATE: usize = 48_000;
/// 10 ms: 480 stereo samples of 2 x 2 bytes.
const CHUNK: usize = RATE / 100 * 4;

/// Ends by itself when the receiver is dropped.
pub fn start(dev: bool) -> Receiver<Vec<u8>> {
    let (tx, rx) = channel(30);
    std::thread::spawn(move || {
        unsafe { timeBeginPeriod(1) };
        if dev {
            tone(&tx);
        } else {
            let mut said = String::new();
            while !tx.is_closed() {
                // Also ends when headphones are plugged in: then listen there.
                if let Err(e) = listen(&tx) {
                    let why = format!("sound: {e:#}");
                    if why != said {
                        log(LOG, &why);
                        said = why;
                    }
                    std::thread::sleep(Duration::from_millis(1000));
                }
            }
        }
        unsafe { timeEndPeriod(1) };
    });
    rx
}

/// Cuts what comes in into equal chunks and leaves out long silence.
struct Cutter<'a> {
    tx: &'a Sender<Vec<u8>>,
    rest: Vec<u8>,
    silent: u32,
}

impl Cutter<'_> {
    fn add(&mut self, pcm: &[u8]) {
        self.rest.extend(pcm);
        while self.rest.len() >= CHUNK {
            let c: Vec<u8> = self.rest.drain(..CHUNK).collect();
            self.silent = if c.iter().all(|b| *b == 0) { self.silent.saturating_add(1) } else { 0 };
            // One second of silence is sent, in case it is only a pause.
            if self.silent <= 100 {
                if let Err(TrySendError::Full(_)) = self.tx.try_send(frame(KIND_SOUND, &[&c])) {
                    // The network is stuck. Late sound is useless, so it is lost.
                }
            }
        }
    }
}

fn speakers() -> Result<IMMDevice> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        Ok(all.GetDefaultAudioEndpoint(eRender, eConsole)?)
    }
}

fn id(d: &IMMDevice) -> Result<String> {
    unsafe {
        let p = d.GetId()?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s?)
    }
}

fn format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

fn listen(tx: &Sender<Vec<u8>>) -> Result<()> {
    unsafe {
        let device = speakers()?;
        let mine = id(&device)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            2_000_000, // 200 ms
            0,
            &format(),
            None,
        )?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        log(LOG, "sound: listening");
        let mut out = Cutter { tx, rest: Vec::new(), silent: 0 };
        let mut looked = Instant::now();
        while !tx.is_closed() {
            std::thread::sleep(Duration::from_millis(5));
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let n = frames as usize * 4;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    out.add(&vec![0; n]);
                } else {
                    out.add(std::slice::from_raw_parts(data, n));
                }
                capture.ReleaseBuffer(frames)?;
            }
            if looked.elapsed() > Duration::from_secs(1) {
                looked = Instant::now();
                if id(&speakers()?)? != mine {
                    break;
                }
            }
        }
        let _ = client.Stop();
        Ok(())
    }
}

/// A made-up sound for tests: 440 Hz on the left, 880 Hz on the right.
fn tone(tx: &Sender<Vec<u8>>) {
    let mut out = Cutter { tx, rest: Vec::new(), silent: 0 };
    let (t0, mut n) = (Instant::now(), 0usize);
    while !tx.is_closed() {
        while n < t0.elapsed().as_millis() as usize * RATE / 1000 {
            let s = |hz: f32| ((n as f32 / RATE as f32 * hz % 1.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
            out.add(&[s(440.0).to_le_bytes(), s(880.0).to_le_bytes()].concat());
            n += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Changes what is given and returns how it is now.
pub fn volume(level: Option<f32>, mute: Option<bool>, dev: bool) -> Result<Value> {
    let level = level.map(|v| v.clamp(0.0, 1.0));
    if dev {
        static FAKE: Mutex<(f32, bool)> = Mutex::new((0.5, false));
        let mut f = FAKE.lock().unwrap_or_else(|e| e.into_inner());
        *f = (level.unwrap_or(f.0), mute.unwrap_or(f.1));
        return Ok(json!({"t": "volume", "v": f.0, "mute": f.1}));
    }
    unsafe {
        let v: IAudioEndpointVolume = speakers()?.Activate(CLSCTX_ALL, None)?;
        if let Some(x) = level {
            v.SetMasterVolumeLevelScalar(x, std::ptr::null())?;
        }
        if let Some(m) = mute {
            v.SetMute(m, std::ptr::null())?;
        }
        Ok(json!({"t": "volume", "v": v.GetMasterVolumeLevelScalar()?, "mute": v.GetMute()?.as_bool()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_silence_is_left_out() {
        let (tx, mut rx) = channel(1000);
        let mut c = Cutter { tx: &tx, rest: Vec::new(), silent: 0 };
        c.add(&vec![0; CHUNK * 300]);
        c.add(&vec![1; CHUNK + 7]);
        let mut n = 0;
        while let Ok(f) = rx.try_recv() {
            assert_eq!(f.len(), CHUNK + 5);
            n += 1;
        }
        assert_eq!(n, 101);
    }

    /// Plays a tone about 70 dB below full on the real speakers, far too quiet to
    /// hear, and checks that listening works. Nothing that is heard is kept.
    /// Only when asked: cargo test -- --ignored
    #[test]
    #[ignore]
    fn the_real_speakers_can_be_heard() {
        unsafe {
            let client: IAudioClient = speakers().unwrap().Activate(CLSCTX_ALL, None).unwrap();
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20_000_000, 0, &format(), None).unwrap();
            let render: IAudioRenderClient = client.GetService().unwrap();
            let size = client.GetBufferSize().unwrap();
            let p = render.GetBuffer(size).unwrap() as *mut i16;
            for i in 0..size as usize {
                let v = ((i as f32 * 440.0 / RATE as f32 * std::f32::consts::TAU).sin() * 10.0) as i16;
                *p.add(i * 2) = v;
                *p.add(i * 2 + 1) = v;
            }
            render.ReleaseBuffer(size, 0).unwrap();
            let mut rx = start(false);
            std::thread::sleep(Duration::from_millis(300));
            client.Start().unwrap();
            std::thread::sleep(Duration::from_millis(1500));
            let (mut n, mut loud) = (0, 0);
            while let Ok(f) = rx.try_recv() {
                n += 1;
                loud += f[5..].iter().any(|b| *b != 0) as u32;
            }
            println!("chunks={n} with sound={loud}");
            println!("volume can be read: {}", volume(None, None, false).is_ok());
            assert!(loud >= 25); // the queue holds 30
        }
    }
}
