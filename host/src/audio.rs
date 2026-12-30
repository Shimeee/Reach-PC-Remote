//! What the PC is playing, as 16-bit stereo at 48 kHz (1.5 Mbit/s, or compressed
//! for slow lines), and the PC's own volume.

use std::mem::ManuallyDrop;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{json, Value};
use tokio::sync::mpsc::{channel, error::TrySendError, Receiver, Sender};
use windows::core::{implement, Interface, Ref, HRESULT};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VT_BLOB;

use crate::aac;
use crate::net::{frame, LOG};
use crate::util::log;

const KIND_SOUND: u8 = 20;
const KIND_AAC: u8 = 21;
const RATE: usize = 48_000;
/// 10 ms: 480 stereo samples of 2 x 2 bytes.
const CHUNK: usize = RATE / 100 * 4;

/// Ends by itself when the receiver is dropped.
pub fn start(dev: bool, aac: bool) -> Receiver<Vec<u8>> {
    let (tx, rx) = channel(30);
    std::thread::spawn(move || {
        unsafe { timeBeginPeriod(1) };
        if dev {
            tone(&tx, aac);
        } else {
            let mut said = String::new();
            while !tx.is_closed() {
                // Also ends when headphones are plugged in: then listen there.
                if let Err(e) = listen(&tx, aac) {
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
    aac: Option<aac::Encoder>,
}

impl<'a> Cutter<'a> {
    fn new(tx: &'a Sender<Vec<u8>>, aac: bool) -> Result<Self> {
        let aac = if aac { Some(aac::Encoder::new()?) } else { None };
        Ok(Cutter { tx, rest: Vec::new(), silent: 0, aac })
    }

    fn add(&mut self, pcm: &[u8]) -> Result<()> {
        self.rest.extend(pcm);
        while self.rest.len() >= CHUNK {
            let c: Vec<u8> = self.rest.drain(..CHUNK).collect();
            self.silent = if c.iter().all(|b| *b == 0) { self.silent.saturating_add(1) } else { 0 };
            // One second of silence is sent, in case it is only a pause.
            if self.silent <= 100 {
                let ready = match &mut self.aac {
                    Some(e) => e.encode(&c)?.iter().map(|p| frame(KIND_AAC, &[p])).collect(),
                    None => vec![frame(KIND_SOUND, &[&c])],
                };
                for f in ready {
                    if let Err(TrySendError::Full(_)) = self.tx.try_send(f) {
                        // The network is stuck. Late sound is useless, so it is lost.
                    }
                }
            }
        }
        Ok(())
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

fn begin(c: &IAudioClient) -> Result<()> {
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // 200 ms
    Ok(unsafe { c.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format(), None) }?)
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Ready(std::sync::mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Ready_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// The sound of every program except `quiet`, taken before the PC's own volume is
/// applied: the PC can be muted while the phone plays on. What the speakers get,
/// which is the older way to listen, falls silent with them.
fn programs(quiet: u32) -> Result<IAudioClient> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut want = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: quiet,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        // Points at `want`, so it must not be cleaned up like one that owns its data.
        let mut p = ManuallyDrop::new(PROPVARIANT::default());
        let inner = &mut *p.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob =
            BLOB { cbSize: size_of_val(&want) as u32, pBlobData: &mut want as *mut _ as *mut u8 };
        let (tx, rx) = std::sync::mpsc::channel();
        let done: IActivateAudioInterfaceCompletionHandler = Ready(tx).into();
        let op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*p),
            &done,
        )?;
        rx.recv_timeout(Duration::from_secs(3)).context("Windows did not answer")?;
        let (mut result, mut client) = (HRESULT(0), None);
        op.GetActivateResult(&mut result, &mut client)?;
        result.ok()?;
        let client: IAudioClient = client.context("no audio client")?.cast()?;
        begin(&client)?;
        Ok(client)
    }
}

fn output(d: &IMMDevice) -> Result<IAudioClient> {
    let c: IAudioClient = unsafe { d.Activate(CLSCTX_ALL, None)? };
    begin(&c)?;
    Ok(c)
}

fn listen(tx: &Sender<Vec<u8>>, aac: bool) -> Result<()> {
    match programs(std::process::id()) {
        Ok(c) => {
            log(LOG, "sound: listening to the programs");
            hear(tx, c, None, aac)
        }
        Err(e) => {
            log(LOG, &format!("sound: listening to the speakers, because {e:#}"));
            let d = speakers()?;
            hear(tx, output(&d)?, Some(id(&d)?), aac)
        }
    }
}

/// With a device id, returns when Windows starts to use another device.
fn hear(tx: &Sender<Vec<u8>>, client: IAudioClient, mine: Option<String>, aac: bool) -> Result<()> {
    unsafe {
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut out = Cutter::new(tx, aac)?;
        let mut looked = Instant::now();
        while !tx.is_closed() {
            std::thread::sleep(Duration::from_millis(5));
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let n = frames as usize * 4;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    out.add(&vec![0; n])?;
                } else {
                    out.add(std::slice::from_raw_parts(data, n))?;
                }
                capture.ReleaseBuffer(frames)?;
            }
            if looked.elapsed() > Duration::from_secs(1) {
                looked = Instant::now();
                if mine.is_some() && mine != Some(id(&speakers()?)?) {
                    break;
                }
            }
        }
        let _ = client.Stop();
        Ok(())
    }
}

/// A made-up sound for tests: 440 Hz on the left, 880 Hz on the right.
fn tone(tx: &Sender<Vec<u8>>, aac: bool) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut out = Cutter::new(tx, aac).expect("AAC");
    let (t0, mut n) = (Instant::now(), 0usize);
    while !tx.is_closed() {
        while n < t0.elapsed().as_millis() as usize * RATE / 1000 {
            let s = |hz: f32| ((n as f32 / RATE as f32 * hz % 1.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
            let _ = out.add(&[s(440.0).to_le_bytes(), s(880.0).to_le_bytes()].concat());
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
        let mut c = Cutter::new(&tx, false).unwrap();
        c.add(&vec![0; CHUNK * 300]).unwrap();
        c.add(&vec![1; CHUNK + 7]).unwrap();
        let mut n = 0;
        while let Ok(f) = rx.try_recv() {
            assert_eq!(f.len(), CHUNK + 5);
            n += 1;
        }
        assert_eq!(n, 101);
    }

    /// Plays a tone of 12 kHz about 70 dB below full on the real speakers, which
    /// nobody hears, and listens in both ways. Nothing that is heard is kept.
    /// Only when asked: cargo test -- --ignored
    #[test]
    #[ignore]
    fn the_real_speakers_can_be_heard() {
        const HZ: f32 = 12_000.0; // 120 whole waves in a chunk
        unsafe {
            let client: IAudioClient = speakers().unwrap().Activate(CLSCTX_ALL, None).unwrap();
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 30_000_000, 0, &format(), None).unwrap();
            let render: IAudioRenderClient = client.GetService().unwrap();
            let size = client.GetBufferSize().unwrap();
            let p = render.GetBuffer(size).unwrap() as *mut i16;
            for i in 0..size as usize {
                let v = ((i as f32 * HZ / RATE as f32 * std::f32::consts::TAU).sin() * 10.0).round() as i16;
                *p.add(i * 2) = v;
                *p.add(i * 2 + 1) = v;
            }
            render.ReleaseBuffer(size, 0).unwrap();
            client.Start().unwrap();

            // How loud the tone is in the typical chunk, whatever else is playing.
            let loudness = |open: Box<dyn Fn() -> IAudioClient + Send>| {
                let (tx, mut rx) = channel(300);
                let t = std::thread::spawn(move || hear(&tx, open(), None, false).unwrap());
                std::thread::sleep(Duration::from_millis(1200));
                let mut each = Vec::new();
                while let Ok(f) = rx.try_recv() {
                    let (mut re, mut im) = (0f64, 0f64);
                    for (n, x) in f[5..].chunks(4).enumerate() {
                        let a = (n as f64 * HZ as f64 / RATE as f64).fract() * std::f64::consts::TAU;
                        let v = i16::from_le_bytes([x[0], x[1]]) as f64;
                        re += v * a.cos();
                        im += v * a.sin();
                    }
                    each.push(2.0 * re.hypot(im) / 480.0);
                }
                drop(rx);
                t.join().unwrap();
                each.sort_by(f64::total_cmp);
                each[each.len() / 2]
            };
            let after = loudness(Box::new(|| output(&speakers().unwrap()).unwrap()));
            // This test plays the tone itself, so another program is left out.
            let mut other = std::process::Command::new("ping")
                .args(["-n", "9", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let quiet = other.id();
            let before = loudness(Box::new(move || programs(quiet).unwrap()));
            let _ = other.kill();
            println!(
                "played at 10: {after:.1} from the speakers, {before:.1} from the programs, {}",
                volume(None, None, false).unwrap()
            );
            assert!((8.0..12.0).contains(&before));
        }
    }
}
