//! Streams the screen to one phone: capture, encode, and hold back when the
//! network is slower than the picture, so what the phone shows is never old.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc::{channel, Receiver, Sender};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::capture::{Capturer, Change, Picture, Pointer};
use crate::desktop::InputDesktop;
use crate::encode::{Encoder, Packet};
use crate::net::{frame, json_frame, LOG};
use crate::util::log;

const KIND_VIDEO: u8 = 10;
const KIND_POINTER: u8 = 11;
const KIND_SHAPE: u8 = 12;
/// Frames on their way that the phone has not confirmed yet, on a near network.
/// A longer way holds more of them.
const IN_FLIGHT: u32 = 5;
/// How much longer than its shortest lately a trip may take before the network
/// counts as crowded.
const CROWDED: Duration = Duration::from_millis(60);
/// After the screen stops changing, the last picture is sent a few more times:
/// each pass sharpens what was rushed while it moved.
const POLISH: u32 = 10;

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Options {
    /// Highest picture height to send; the shape of the screen is kept.
    height: u32,
    fps: u32,
    kbps: u32,
    /// Where to begin when the way there may be slower than `kbps`.
    #[serde(skip)]
    first: Option<u32>,
    /// On the internet even one picture too many on its way delays every click.
    #[serde(skip)]
    careful: bool,
}

impl Options {
    /// Nobody knows how fast two internet lines are: begin low, then rise.
    pub fn for_internet(self) -> Self {
        Options { first: Some(2500), careful: true, ..self }
    }
    /// About 400 kbit/s, shared with the sound and files. See far::RELAY.
    pub fn for_relay(self) -> Self {
        Options { height: self.height.min(720), fps: self.fps.min(8), kbps: 170, first: None, careful: true }
    }
}

/// The connection's side of a running stream. Dropping it ends the stream.
pub struct Link {
    state: Arc<State>,
    out: Sender<Vec<u8>>,
}

#[derive(Default)]
struct State {
    stop: AtomicBool,
    key: AtomicBool,
    acked: AtomicU32,
    /// When each unconfirmed frame was sent, and how long confirming took lately.
    sent: Mutex<VecDeque<(u32, Instant, usize)>>,
    trips: Mutex<Trips>,
}

/// How long confirming a frame takes: the latest, and the shortest of the last
/// ten to twenty seconds, which is the distance without any queue.
struct Trips {
    last: Duration,
    now: Duration,
    before: Duration,
    since: Instant,
}

impl Default for Trips {
    fn default() -> Self {
        Trips { last: Duration::ZERO, now: Duration::MAX, before: Duration::MAX, since: Instant::now() }
    }
}

impl Trips {
    fn add(&mut self, t: Duration) {
        if self.since.elapsed() > Duration::from_secs(10) {
            self.before = std::mem::replace(&mut self.now, Duration::MAX);
            self.since = Instant::now();
        }
        self.last = t;
        self.now = self.now.min(t);
    }
    fn shortest(&self) -> Duration {
        let s = self.now.min(self.before);
        if s == Duration::MAX { Duration::ZERO } else { s }
    }
    fn crowded(&self) -> bool {
        self.last > self.shortest() + CROWDED
    }
    /// How many bytes may be on their way at this bitrate: what fits the way
    /// there and back, and a little more. An encoder that is given a film
    /// sends more than it was told, and frames alone would not show it.
    fn room(&self, kbps: u32) -> usize {
        let way = self.shortest().min(Duration::from_millis(500)) + Duration::from_millis(150);
        (kbps as f32 * 125.0 * way.as_secs_f32()) as usize
    }
    /// Enough frames to fill the way there and back, and a few more.
    fn in_flight(&self, fps: u32) -> u32 {
        let far = self.shortest().saturating_sub(Duration::from_millis(50)).min(Duration::from_millis(500));
        IN_FLIGHT + (far.as_secs_f32() * fps as f32).ceil() as u32
    }
}

impl Link {
    pub fn ack(&self, seq: u32) {
        let mut sent = self.state.sent.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(&(s, at, _)) = sent.front() {
            if s > seq {
                break;
            }
            sent.pop_front();
            if s == seq {
                self.state.trips.lock().unwrap_or_else(|e| e.into_inner()).add(at.elapsed());
            }
        }
        self.state.acked.fetch_max(seq, SeqCst);
    }
    pub fn want_key(&self) {
        self.state.key.store(true, SeqCst);
    }
    pub fn pong(&self) {
        let _ = self.out.try_send(json_frame(&json!({"t": "pong"})));
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.state.stop.store(true, SeqCst);
    }
}

pub fn start(o: Options, dev: bool) -> (Link, Receiver<Vec<u8>>) {
    let o = Options { height: o.height.clamp(240, 2160), fps: o.fps.clamp(5, 60), kbps: o.kbps.clamp(100, 50_000), ..o };
    let state = Arc::new(State::default());
    let (tx, rx) = channel(32);
    let link = Link { state: state.clone(), out: tx.clone() };
    std::thread::spawn(move || {
        unsafe { timeBeginPeriod(1) };
        let mut job = Job { o, dev, state, tx, seq: 0, kbps: o.first.unwrap_or(o.kbps).min(o.kbps) };
        let mut waiting = false;
        while !job.over() {
            // Every try gets a new thread: one that follows the desktop to the
            // sign-in screen must not own any windows yet.
            let r = std::thread::scope(|s| s.spawn(|| job.run(&mut waiting)).join());
            let why = match r {
                Ok(Ok(())) => break,
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => "the screen thread crashed".into(),
            };
            if job.over() {
                break;
            }
            // Switching desktops looks like an error once; report only lasting ones.
            if waiting {
                std::thread::sleep(Duration::from_millis(400));
            } else {
                waiting = true;
                log(LOG, &format!("screen restarts: {why}"));
                let _ = job.tx.blocking_send(json_frame(&json!({"t": "screen", "state": "waiting"})));
            }
        }
        unsafe { timeEndPeriod(1) };
    });
    (link, rx)
}

struct Job {
    o: Options,
    dev: bool,
    state: Arc<State>,
    tx: Sender<Vec<u8>>,
    seq: u32,
    kbps: u32,
}

enum Source {
    Real(Capturer),
    Test { picture: Picture, pixels: Vec<u8>, tick: u32, at: Instant },
}

impl Source {
    fn picture(&self) -> &Picture {
        match self {
            Source::Real(c) => &c.picture,
            Source::Test { picture, .. } => picture,
        }
    }
    fn poll(&mut self, ms: u32) -> Result<Change> {
        match self {
            Source::Real(c) => c.poll(ms),
            Source::Test { picture, pixels, tick, at } => {
                // Like a monitor, it does not change more than 60 times a second.
                // Painting without a limit buries the graphics card in work.
                let left = Duration::from_millis(15).saturating_sub(at.elapsed());
                let wait = Duration::from_millis(ms as u64);
                std::thread::sleep(left.min(wait));
                if left > wait {
                    return Ok(Change::default());
                }
                *at = Instant::now();
                if *tick > 60 && dev_screen("still") {
                    return Ok(Change::default());
                }
                let old = *tick;
                *tick += 1;
                test_picture(pixels, picture.width as usize, old, *tick);
                if dev_screen("busy") {
                    busy(pixels, picture.width as usize, *tick);
                }
                picture.paint(pixels);
                let t = *tick as i32;
                let pointer = Some(Pointer { x: 200 + t % 600, y: 900, visible: true });
                let shape = (t == 1).then(|| crate::capture::Shape {
                    width: 24,
                    height: 24,
                    rgba: [255, 0, 255, 255].repeat(24 * 24),
                });
                Ok(Change { picture: true, pointer, shape })
            }
        }
    }
}

/// Tests can ask for a screen that stops changing, a lively one, or the real one.
fn dev_screen(kind: &str) -> bool {
    std::env::var("REACH_DEV_SCREEN").is_ok_and(|v| v == kind)
}

/// Red, green, blue, white and black bars, a grey ramp, fine lines, a moving box.
fn test_picture(px: &mut [u8], w: usize, old: u32, now: u32) {
    let h = px.len() / 4 / w;
    let set = |px: &mut [u8], x: usize, y: usize, c: [u8; 3]| {
        px[(y * w + x) * 4..][..4].copy_from_slice(&[c[2], c[1], c[0], 255]);
    };
    let back = |x: usize, y: usize| -> [u8; 3] {
        if y < h / 3 {
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255], [0, 0, 0]][x * 5 / w]
        } else if y < h / 2 {
            [(x * 256 / w) as u8; 3]
        } else if y < h * 5 / 8 {
            [if x % 4 < 2 { 230 } else { 30 }; 3]
        } else {
            [40, 44, 52]
        }
    };
    if now == 1 {
        for y in 0..h {
            for x in 0..w {
                set(px, x, y, back(x, y));
            }
        }
    }
    for (t, on) in [(old, false), (now, true)] {
        let bx = (t as usize * 12) % (w - 160);
        for y in h * 3 / 4..h * 3 / 4 + 160 {
            for x in bx..bx + 160 {
                set(px, x, y, if on { [255, 160, 0] } else { back(x, y) });
            }
        }
    }
}

/// Something like a film in a window: a third of the screen, never the same.
fn busy(px: &mut [u8], w: usize, tick: u32) {
    let h = px.len() / 4 / w;
    let mut n = tick.wrapping_mul(2_654_435_761);
    for y in (h / 8..h * 5 / 8).step_by(8) {
        for x in (w / 8..w * 5 / 8).step_by(8) {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let c = [(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, 255];
            for row in y..y + 8 {
                px[(row * w + x) * 4..][..32].copy_from_slice(&c.repeat(8));
            }
        }
    }
}

impl Job {
    fn over(&self) -> bool {
        self.state.stop.load(SeqCst) || self.tx.is_closed()
    }

    fn run(&mut self, waiting: &mut bool) -> Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        // Leaked on purpose: this thread ends attached to it.
        let made_up = self.dev && !dev_screen("real");
        let desk = if made_up { None } else { Some(InputDesktop::attach()?) };
        let mut source = if made_up {
            let picture = Picture::blank()?;
            let pixels = vec![0; (picture.width * picture.height * 4) as usize];
            Source::Test { picture, pixels, tick: 0, at: Instant::now() }
        } else {
            Source::Real(Capturer::new()?)
        };
        let (sw, sh) = (source.picture().width, source.picture().height);
        let h = self.o.height.min(sh) & !1;
        let w = (sw * h / sh) & !1;
        let mut enc = Encoder::new(source.picture(), (w, h), self.o.fps, self.kbps).context("encoder")?;
        log(LOG, &format!("screen {sw}x{sh} as {w}x{h}, {} fps, {} kbps, {}", self.o.fps, self.kbps, enc.name));
        self.tx.blocking_send(json_frame(&json!({
            "t": "screen", "state": "on", "sw": sw, "sh": sh, "w": w, "h": h
        })))?;
        *waiting = false;

        let step = Duration::from_micros(1_000_000 / self.o.fps as u64);
        let mut next = Instant::now();
        let mut key = true;
        let mut dirty = false;
        let mut polish = 0;
        let mut pointer = (Pointer::default(), false, Instant::now());
        let mut pace = Pace::new();
        let mut seen = false;
        loop {
            if self.over() {
                return Ok(());
            }
            let left = next.saturating_duration_since(Instant::now()).as_millis() as u32;
            let busy = dirty || polish > 0 || pointer.1;
            let c = source.poll(if busy { left.clamp(1, 8) } else { 50 })?;
            if c.picture {
                dirty = true;
                seen = true;
            }
            if let Some(s) = c.shape {
                let head = [s.width.to_be_bytes(), s.height.to_be_bytes()].concat();
                self.tx.blocking_send(frame(KIND_SHAPE, &[&head, &s.rgba]))?;
            }
            if let Some(p) = c.pointer {
                pointer.1 |= p != pointer.0;
                pointer.0 = p;
            }
            // Lost ones do not matter, the next position replaces them.
            if pointer.1 && pointer.2.elapsed() > Duration::from_millis(8) {
                let p = pointer.0;
                let b = [(p.x as i16).to_be_bytes(), (p.y as i16).to_be_bytes()].concat();
                if self.tx.try_send(frame(KIND_POINTER, &[&b, &[p.visible as u8]])).is_ok() {
                    pointer.1 = false;
                    pointer.2 = Instant::now();
                }
            }
            if self.state.key.swap(false, SeqCst) {
                key = true;
            }
            // Before the first real picture there would only be black to send.
            if !seen || !(dirty || key || polish > 0) || Instant::now() < next {
                continue;
            }
            let (most, room, crowded) = {
                let t = self.state.trips.lock().unwrap_or_else(|e| e.into_inner());
                (t.in_flight(self.o.fps), t.room(self.kbps), t.crowded())
            };
            let full = self.o.careful && {
                let sent = self.state.sent.lock().unwrap_or_else(|e| e.into_inner());
                sent.iter().map(|f| f.2).sum::<usize>() > room
            };
            if full || self.seq - self.state.acked.load(SeqCst) >= most {
                pace.held = true;
                continue;
            }
            let fresh = dirty;
            for p in enc.encode(source.picture(), key)? {
                self.send(p)?;
            }
            polish = if fresh { POLISH } else { polish.saturating_sub(1) };
            dirty = false;
            key = false;
            // Behind schedule: go on from now instead of rushing to catch up.
            next = (next + if fresh { step } else { step * 3 }).max(Instant::now());
            if let Some(kbps) = pace.adjust(self.kbps, self.o.kbps, crowded) {
                self.kbps = kbps;
                enc.set_kbps(kbps);
            }
            let _ = &desk;
        }
    }

    fn send(&mut self, p: Packet) -> Result<()> {
        self.seq += 1;
        self.state.sent.lock().unwrap_or_else(|e| e.into_inner()).push_back((self.seq, Instant::now(), p.data.len()));
        let f = frame(KIND_VIDEO, &[&[p.key as u8], &self.seq.to_be_bytes(), &p.data]);
        self.tx.blocking_send(f).context("the phone left")
    }
}

/// Lowers the bitrate when the network cannot keep up, raises it again slowly.
struct Pace {
    held: bool,
    since: Instant,
    good: u32,
}

impl Pace {
    fn new() -> Self {
        Pace { held: false, since: Instant::now(), good: 0 }
    }

    fn adjust(&mut self, now: u32, most: u32, crowded: bool) -> Option<u32> {
        if self.since.elapsed() < Duration::from_millis(500) {
            return None;
        }
        self.since = Instant::now();
        let slow = std::mem::take(&mut self.held) && crowded;
        let want = if slow {
            self.good = 0;
            (now * 7 / 10).max(100)
        } else {
            self.good += 1;
            if self.good < 6 {
                return None;
            }
            self.good = 0;
            (now * 5 / 4).min(most)
        };
        (want != now).then_some(want)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_way_is_not_a_crowded_one() {
        let ms = Duration::from_millis;
        let mut t = Trips::default();
        assert!(t.in_flight(30) == IN_FLIGHT && !t.crowded());
        [9, 12, 30].iter().for_each(|n| t.add(ms(*n)));
        assert!(t.in_flight(60) == IN_FLIGHT && !t.crowded());

        let mut t = Trips::default();
        [150, 170, 190].iter().for_each(|n| t.add(ms(*n)));
        assert!(!t.crowded());
        // 100 ms more than at home hold three more frames at 30 a second.
        assert_eq!(t.in_flight(30), IN_FLIGHT + 3);
        t.add(ms(240));
        assert!(t.crowded());
        // 1000 kbit/s for 300 ms.
        assert_eq!(t.room(1000), 37_500);
        // Another network: the old distance is forgotten in time.
        t.since = Instant::now() - Duration::from_secs(11);
        t.add(ms(400));
        assert!(t.crowded());
        t.since = Instant::now() - Duration::from_secs(11);
        t.add(ms(400));
        assert!(!t.crowded());
    }
}
