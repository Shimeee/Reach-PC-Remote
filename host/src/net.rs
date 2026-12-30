//! The network side: TLS on one TCP port, one short frame per message.
//!
//! Frame: u32 big-endian length, then one kind byte and the payload.
//! A connection must pair (one-time token) or say hello (saved key) first.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc::Receiver, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use crate::far::{Far, Io, Tunnel};
use crate::input::{self, Button, Event, Mod};
use crate::store::{self, Store};
use crate::util::{exe_dir, log};
use crate::timer::Timers;
use crate::{audio, cast, far, helper, local, power, screen};

pub const PORT: u16 = 47820;
pub const LOG: &str = "agent.log";
const PAIRING_TIME: Duration = Duration::from_secs(180);
pub const KIND_JSON: u8 = 1;
const KIND_MOVE: u8 = 2;
const KIND_SCROLL: u8 = 3;
const KIND_PLACE: u8 = 4;
const KIND_ACK: u8 = 13;
pub const KIND_DATA: u8 = 30;

pub struct Mode {
    dir: PathBuf,
    port: u16,
    pub pipe: &'static str,
    pub dev: bool,
    locked: bool,
    /// Development: the only folder a phone sees.
    files: PathBuf,
}

impl Mode {
    pub fn installed() -> Self {
        Mode { dir: exe_dir().join("data"), port: PORT, pipe: local::PIPE, dev: false, locked: false, files: PathBuf::new() }
    }
    /// The development agent is only reachable from this PC.
    fn bind(&self) -> Ipv4Addr {
        if self.dev { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED }
    }
    pub fn dev(dir: &str) -> Self {
        let locked = std::env::var_os("REACH_DEV_LOCKED").is_some();
        let files = PathBuf::from(dir).join("files");
        let _ = std::fs::create_dir_all(&files);
        Mode { dir: dir.into(), port: PORT + 1, pipe: local::DEV_PIPE, dev: true, locked, files }
    }
}

struct Pairing {
    token: String,
    until: Instant,
}

pub struct Shared {
    pub mode: Mode,
    pub store: Mutex<Store>,
    pub far: Far,
    pairing: Mutex<Option<Pairing>>,
    connected: Mutex<Vec<String>>,
    fingerprint: String,
    input: Sender<Event>,
    awake: Sender<power::Awake>,
    transfers: AtomicUsize,
    /// Phones that show their own screen here.
    casting: AtomicUsize,
    pub cast: cast::Cast,
    timers: Timers,
    /// Announces the id of a phone that was just removed.
    removed: broadcast::Sender<String>,
}

/// ring builds without extra tools. Its only drawback here: no post-quantum keys.
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

impl Shared {
    /// Hears the id of every phone that is removed from now on.
    pub fn removed(&self) -> broadcast::Receiver<String> {
        self.removed.subscribe()
    }

    fn keep_awake(&self) {
        // Held until it is sent, so that the newest state is also the last one said.
        let connected = lock(&self.connected);
        let how = if !connected.is_empty() || self.casting.load(SeqCst) > 0 {
            power::Awake::Screen
        } else if self.transfers.load(SeqCst) > 0 {
            power::Awake::System
        } else {
            power::Awake::No
        };
        let _ = self.awake.send(how);
    }
}

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn run(mode: Mode) -> Result<()> {
    let store = Store::open(&mode.dir)?;
    let id = store.identity()?;
    let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(vec![id.cert], id.key)?;
    let (awake, connected) = std::sync::mpsc::channel();
    if !mode.dev {
        power::stay_awake(connected);
    }
    let shared = Arc::new(Shared {
        awake,
        transfers: AtomicUsize::new(0),
        casting: AtomicUsize::new(0),
        cast: Default::default(),
        timers: Timers::open(&mode.dir),
        far: Far::new(store.far()),
        input: input::start(mode.dev),
        store: Mutex::new(store),
        pairing: Mutex::new(None),
        connected: Mutex::new(Vec::new()),
        fingerprint: id.fingerprint,
        removed: broadcast::channel(8).0,
        mode,
    });
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?.block_on(
        async move {
            let listener = TcpListener::bind((shared.mode.bind(), shared.mode.port))
                .await
                .with_context(|| format!("port {}", shared.mode.port))?;
            log(LOG, &format!("listening on port {}", shared.mode.port));
            tokio::spawn(local::serve(shared.clone()));
            tokio::spawn(watch_timer(shared.clone()));
            let tls = TlsAcceptor::from(Arc::new(tls));
            tokio::spawn(far::run(shared.clone(), tls.clone()));
            accept(listener, tls, shared).await
        },
    )
}

async fn accept(listener: TcpListener, tls: TlsAcceptor, shared: Arc<Shared>) -> Result<()> {
    // Strangers can hold at most this many connections, and only briefly.
    let strangers = Arc::new(Semaphore::new(16));
    loop {
        let (tcp, from) = match listener.accept().await {
            Ok(x) => x,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Ok(slot) = strangers.clone().try_acquire_owned() else { continue };
        let _ = tcp.set_nodelay(true);
        tokio::spawn(serve(Box::new(tcp), from.to_string(), None, tls.clone(), shared.clone(), Some(slot)));
    }
}

/// One connection from its greeting to its end. `via` is the tunnel it came
/// through; `slot` is given back as soon as the phone said who it is.
pub async fn serve(
    io: Box<dyn Io>,
    from: String,
    via: Option<Arc<Tunnel>>,
    tls: TlsAcceptor,
    shared: Arc<Shared>,
    slot: Option<OwnedSemaphorePermit>,
) {
    let via = via.as_ref();
    // A click must not wait for a picture, nor a picture for a file.
    let hello = timeout(Duration::from_secs(10), greet(io, &tls, &shared, via)).await;
    drop(slot);
    match hello {
        Ok(Ok(Some((stream, id, Role::Screen(o))))) => {
            stream.get_ref().0.rank(1);
            if let Err(e) = show_screen(stream, &id, o, &shared, via).await {
                log(LOG, &format!("{from} screen: {e:#}"));
            }
        }
        Ok(Ok(Some((stream, id, Role::Sound { aac })))) => {
            stream.get_ref().0.rank(2);
            let _live = via.map(|t| t.live(far::SOUND));
            let out = audio::start(shared.mode.dev, aac);
            if let Err(e) = pump(stream, &id, &shared, None, out, |_, _| Ok(())).await {
                log(LOG, &format!("{from} sound: {e:#}"));
            }
        }
        Ok(Ok(Some((stream, id, Role::Files)))) => {
            shared.transfers.fetch_add(1, SeqCst);
            shared.keep_awake();
            let end = files(stream, &id, &shared, via).await;
            shared.transfers.fetch_sub(1, SeqCst);
            shared.keep_awake();
            if let Err(e) = end {
                log(LOG, &format!("{from} files: {e:#}"));
            }
        }
        Ok(Ok(Some((stream, id, Role::Cast)))) => {
            shared.casting.fetch_add(1, SeqCst);
            shared.keep_awake();
            let end = cast::phone(stream, &id, &shared).await;
            shared.casting.fetch_sub(1, SeqCst);
            shared.keep_awake();
            if let Err(e) = end {
                log(LOG, &format!("{from} cast: {e:#}"));
            }
        }
        Ok(Ok(Some((stream, id, Role::Control)))) => {
            stream.get_ref().0.rank(3);
            lock(&shared.connected).push(id.clone());
            shared.keep_awake();
            let end = session(stream, &id, &shared).await;
            let mut c = lock(&shared.connected);
            if let Some(i) = c.iter().position(|x| *x == id) {
                c.swap_remove(i);
            }
            drop(c);
            shared.keep_awake();
            let _ = shared.input.send(Event::ReleaseAll);
            if let Err(e) = end {
                log(LOG, &format!("{from}: {e:#}"));
            }
        }
        Ok(Ok(None)) => {}
        Ok(Err(e)) => log(LOG, &format!("{from} rejected: {e:#}")),
        Err(_) => log(LOG, &format!("{from} rejected: too slow")),
    }
}

pub type Stream = tokio_rustls::server::TlsStream<Box<dyn Io>>;

/// A phone opens one connection to control and one each for the screen and the
/// sound, so a big picture never delays a click.
enum Role {
    Control,
    Screen(screen::Options),
    /// Compressed when the phone asks for it.
    Sound { aac: bool },
    /// One request or one transfer.
    Files,
    /// The phone shows its own screen on this PC.
    Cast,
}

/// Returns the stream once the phone proved who it is; None after pairing,
/// because the phone then connects again with its new key.
async fn greet(
    io: Box<dyn Io>,
    tls: &TlsAcceptor,
    s: &Shared,
    via: Option<&Arc<Tunnel>>,
) -> Result<Option<(Stream, String, Role)>> {
    let mut stream = tls.accept(io).await?;
    let (kind, body) = read_frame(&mut stream, 4096).await?;
    if kind != KIND_JSON {
        bail!("no greeting");
    }
    let m: Value = serde_json::from_slice(&body)?;
    let field = |k: &str| m[k].as_str().unwrap_or_default();
    let reply = match field("t") {
        "pair" if via.is_some() => bail!("pairing only works at home"),
        "pair" => {
            let ok = {
                // One try per code, right or wrong, so it cannot be guessed.
                let code = lock(&s.pairing).take();
                code.is_some_and(|p| {
                    p.until > Instant::now() && store::same(&p.token, field("token"))
                })
            };
            if ok {
                let (id, key) = lock(&s.store).add(field("name"))?;
                log(LOG, &format!("paired phone {id}"));
                json!({"t": "paired", "id": id, "key": key, "pc": pc_info(s)})
            } else {
                json!({"t": "denied", "why": "code"})
            }
        }
        "hello" => {
            let known = lock(&s.store)
                .check(field("id"), field("key"))
                // The tunnel already proved which phone is at its other end.
                .filter(|p| via.is_none_or(|t| p.far.as_ref() == Some(&t.phone)))
                .map(|p| p.id.clone());
            if let Some(id) = known {
                if via.is_none() && lock(&s.store).learn_far(&id, field("far"))? {
                    log(LOG, &format!("phone {id} may now connect from outside"));
                }
                send_json(&mut stream, &json!({"t": "welcome", "pc": pc_info(s)})).await?;
                let role = match field("role") {
                    "" => Role::Control,
                    "screen" => Role::Screen(serde_json::from_value(m["screen"].clone())?),
                    "audio" => Role::Sound { aac: field("codec") == "aac" },
                    "files" => Role::Files,
                    "cast" if via.is_none() => Role::Cast,
                    other => bail!("unknown role {other}"),
                };
                return Ok(Some((stream, id, role)));
            }
            json!({"t": "denied", "why": "unknown"})
        }
        _ => bail!("unknown greeting"),
    };
    send_json(&mut stream, &reply).await?;
    let _ = stream.shutdown().await;
    Ok(None)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Msg {
    Ping,
    Button { b: Button, down: bool },
    Key { k: String, #[serde(default)] mods: Vec<Mod> },
    Text { s: String },
    Power {
        a: power::Action,
        #[serde(default)]
        force: bool,
    },
    /// No action: cancel the timer.
    Timer {
        a: Option<power::Action>,
        #[serde(default)]
        secs: u32,
        #[serde(default)]
        force: bool,
    },
    /// Nothing given: only ask.
    Volume { v: Option<f32>, mute: Option<bool> },
}

async fn session(mut stream: Stream, id: &str, s: &Shared) -> Result<()> {
    let mut removed = s.removed.subscribe();
    if !lock(&s.store).phones.iter().any(|p| p.id == id) {
        return Ok(());
    }
    // Finishes only for this phone: a half-read frame must never be dropped
    // because some other phone was removed.
    let gone = async { while removed.recv().await.is_ok_and(|g| g != id) {} };
    tokio::pin!(gone);
    loop {
        // The phone pings every 5 seconds; silence means it is gone.
        let frame = tokio::select! {
            f = timeout(Duration::from_secs(20), read_frame(&mut stream, 64 * 1024)) => f,
            _ = &mut gone => return Ok(()),
        };
        let (kind, body) = match frame {
            Ok(Ok(f)) => f,
            Ok(Err(_)) => return Ok(()), // hung up
            Err(_) => bail!("the phone went silent"),
        };
        match (kind, &body[..]) {
            (KIND_MOVE, &[a, b, c, d]) => {
                let _ = s.input.send(Event::Move(i16::from_be_bytes([a, b]), i16::from_be_bytes([c, d])));
            }
            (KIND_PLACE, &[a, b, c, d]) => {
                let _ = s.input.send(Event::Place(u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])));
            }
            (KIND_SCROLL, &[a, b, c, d]) => {
                let _ = s.input.send(Event::Scroll(i16::from_be_bytes([a, b]), i16::from_be_bytes([c, d])));
            }
            (KIND_JSON, body) => {
                // An unknown message comes from a newer app; tell it, keep going.
                let reply = match serde_json::from_slice::<Msg>(body) {
                    Ok(m) => handle(m, s),
                    Err(_) => Some(json!({"t": "error", "why": "unsupported"})),
                };
                if let Some(r) = reply {
                    send_json(&mut stream, &r).await?;
                }
            }
            // Something a newer app can do and this PC cannot yet.
            _ => {}
        }
    }
}

async fn show_screen(
    stream: Stream,
    id: &str,
    o: screen::Options,
    s: &Shared,
    via: Option<&Arc<Tunnel>>,
) -> Result<()> {
    // A monitor that went to sleep only wakes up for real input.
    if !s.mode.dev {
        let _ = s.input.send(Event::Move(1, 0));
        let _ = s.input.send(Event::Move(-1, 0));
    }
    let _live = via.map(|t| t.live(far::PICTURE));
    let relayed = match via {
        Some(t) => {
            t.settle().await;
            t.relayed()
        }
        None => false,
    };
    let o = match via {
        Some(_) if relayed => o.for_relay(),
        Some(_) => o.for_internet(),
        None => o,
    };
    // The phone opens the picture again, which then fits the other way.
    let other = async {
        match via {
            Some(t) => t.changes(relayed).await,
            None => std::future::pending().await,
        }
    };
    let (link, out) = screen::start(o, s.mode.dev);
    let show = pump(stream, id, s, via, out, |kind, body| {
        match (kind, body) {
            (KIND_ACK, &[a, b, c, d]) => link.ack(u32::from_be_bytes([a, b, c, d])),
            (KIND_JSON, body) => {
                let m: Value = serde_json::from_slice(body)?;
                match m["t"].as_str() {
                    Some("ping") => link.pong(),
                    Some("key") => link.want_key(),
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    });
    tokio::select! { r = show => r, _ = other => Ok(()) }
}

/// Sends what comes out of `out` until the phone hangs up, goes silent or is removed.
/// `via` is given for pictures, which must not fill up a relay.
async fn pump(
    stream: Stream,
    id: &str,
    s: &Shared,
    via: Option<&Arc<Tunnel>>,
    mut out: Receiver<Vec<u8>>,
    mut heard: impl FnMut(u8, &[u8]) -> Result<()>,
) -> Result<()> {
    let mut removed = s.removed.subscribe();
    if !lock(&s.store).phones.iter().any(|p| p.id == id) {
        return Ok(());
    }
    let (mut from, mut to) = tokio::io::split(stream);
    let send = async {
        loop {
            // A still screen sends nothing for minutes, and the phone takes a silent
            // line for a dead one.
            let frame = match timeout(Duration::from_secs(3), out.recv()).await {
                Ok(Some(f)) => f,
                Ok(None) => return Ok(()),
                Err(_) => json_frame(&json!({"t": "pong"})),
            };
            // Flushed one by one: a frame waiting in a buffer is a late frame.
            let slow = via.is_some_and(|t| t.relayed());
            for piece in frame.chunks(if slow { 2048 } else { frame.len() }) {
                timeout(Duration::from_secs(10), async {
                    to.write_all(piece).await?;
                    to.flush().await
                })
                .await??;
                if let Some(t) = via {
                    t.rest(piece.len(), far::PICTURE).await;
                }
            }
        }
    };
    let receive = async {
        loop {
            let (kind, body) = timeout(Duration::from_secs(20), read_frame(&mut from, 4096)).await??;
            heard(kind, &body)?;
        }
    };
    let gone = async { while removed.recv().await.is_ok_and(|g| g != id) {} };
    let end: Result<()> = tokio::select! { r = send => r, r = receive => r, _ = gone => Ok(()) };
    match end {
        // Hanging up is how the phone ends the stream.
        Err(e) if e.is::<std::io::Error>() => Ok(()),
        r => r,
    }
}

/// Passes everything on to a helper that runs as the signed-in person.
async fn files(mut stream: Stream, id: &str, s: &Shared, via: Option<&Arc<Tunnel>>) -> Result<()> {
    let mut removed = s.removed.subscribe();
    if !lock(&s.store).phones.iter().any(|p| p.id == id) {
        return Ok(());
    }
    let mut helper = match helper::start(s.mode.dev.then_some(&s.mode.files)) {
        Ok(h) => h,
        Err(e) => {
            log(LOG, &format!("files: {e:#}"));
            send_json(&mut stream, &json!({"t": "error", "why": "signin"})).await?;
            let _ = stream.shutdown().await;
            return Ok(());
        }
    };
    let (mut from, mut to) = tokio::io::split(stream);
    let send = async {
        while let Some(b) = helper.from.recv().await {
            let slow = via.is_some_and(|t| t.relayed());
            // Small pieces, so that a relay's queue never gets long, and the
            // phone sees the file move.
            let pieces = match b[..] {
                [_, _, _, _, KIND_DATA, ref data @ ..] if slow => {
                    data.chunks(4096).map(|d| frame(KIND_DATA, &[d])).collect()
                }
                _ => vec![b],
            };
            for piece in pieces {
                timeout(Duration::from_secs(60), async {
                    to.write_all(&piece).await?;
                    to.flush().await
                })
                .await??;
                if let Some(t) = via {
                    t.rest(piece.len(), t.left()).await;
                }
            }
        }
        Ok::<(), anyhow::Error>(())
    };
    let receive = async {
        loop {
            let (kind, body) = timeout(Duration::from_secs(40), read_frame(&mut from, 1 << 20)).await??;
            helper.to.send(frame(kind, &[&body])).await?;
        }
    };
    let gone = async { while removed.recv().await.is_ok_and(|g| g != id) {} };
    let end: Result<()> = tokio::select! { r = send => r, r = receive => r, _ = gone => Ok(()) };
    match end {
        Err(e) if e.is::<std::io::Error>() => Ok(()),
        r => r,
    }
}

async fn watch_timer(s: Arc<Shared>) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(t) = s.timers.due() else { continue };
        log(LOG, &format!("timer: {:?}{}", t.a, if t.force { " forced" } else { "" }));
        if s.mode.dev {
            println!("timer {:?} in {}", t.a, t.left());
        } else if let Err(e) = power::run(t.a, t.force, t.left()) {
            log(LOG, &format!("timer failed: {e:#}"));
            let _ = s.timers.cancel();
        }
    }
}

fn handle(m: Msg, s: &Shared) -> Option<Value> {
    let event = match m {
        // The phone also learns here that a timer went off or came to nothing.
        Msg::Ping => return Some(json!({"t": "pong", "timer": s.timers.info(), "far": s.far.address()})),
        Msg::Button { b, down } => Event::Button(b, down),
        Msg::Text { s } => Event::Text(s),
        Msg::Key { k, mods } => match input::key_by_name(&k) {
            Some(vk) => Event::Key(vk, mods),
            None => return Some(json!({"t": "error", "why": "key"})),
        },
        Msg::Timer { a, secs, force } => {
            return Some(match set_timer(a, secs, force, s) {
                Ok(()) => s.timers.info(),
                Err(e) => {
                    log(LOG, &format!("timer: {e:#}"));
                    json!({"t": "error", "why": "power"})
                }
            })
        }
        Msg::Volume { v, mute } => {
            return Some(audio::volume(v, mute, s.mode.dev).unwrap_or_else(|e| {
                log(LOG, &format!("volume: {e:#}"));
                json!({"t": "error", "why": "volume"})
            }))
        }
        Msg::Power { a, force } => {
            log(LOG, &format!("power: {a:?}{}", if force { " forced" } else { "" }));
            if s.mode.dev {
                println!("power {a:?}{}", if force { " forced" } else { "" });
                // Lets the app's "locked" question be tested without a locked PC.
                if !force && s.mode.locked && matches!(a, power::Action::Shutdown) {
                    return Some(json!({"t": "error", "why": "locked"}));
                }
                return Some(json!({"t": "done"}));
            }
            return Some(match power::run(a, force, 0) {
                Ok(()) => json!({"t": "done"}),
                Err(e) if e.is::<power::Locked>() => json!({"t": "error", "why": "locked"}),
                Err(e) => {
                    log(LOG, &format!("power failed: {e:#}"));
                    json!({"t": "error", "why": "power"})
                }
            });
        }
    };
    let _ = s.input.send(event);
    None
}

fn set_timer(a: Option<power::Action>, secs: u32, force: bool, s: &Shared) -> Result<()> {
    // Also before a new one: the old countdown must not go on beside it.
    if s.timers.cancel()? && !s.mode.dev {
        power::stop_countdown()?;
    }
    match a {
        Some(a) => {
            log(LOG, &format!("timer set: {a:?} in {secs} s"));
            s.timers.start(a, secs, force)
        }
        None => {
            log(LOG, "timer cancelled");
            Ok(())
        }
    }
}

async fn read_frame(r: &mut (impl AsyncRead + Unpin), max: usize) -> Result<(u8, Vec<u8>)> {
    let len = r.read_u32().await? as usize;
    if len == 0 || len > max {
        bail!("bad frame length {len}");
    }
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).await?;
    let kind = buf.remove(0);
    Ok((kind, buf))
}

pub fn frame(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(n + 5);
    out.extend((n as u32 + 1).to_be_bytes());
    out.push(kind);
    parts.iter().for_each(|p| out.extend(*p));
    out
}

pub fn json_frame(v: &Value) -> Vec<u8> {
    frame(KIND_JSON, &[v.to_string().as_bytes()])
}

async fn send_json(w: &mut (impl AsyncWrite + Unpin), v: &Value) -> Result<()> {
    w.write_all(&json_frame(v)).await?;
    w.flush().await?;
    Ok(())
}

fn pc_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

fn pc_info(s: &Shared) -> Value {
    let nets = networks().unwrap_or_default();
    json!({
        "name": pc_name(),
        "port": s.mode.port,
        "screen": true,
        "audio": true,
        "files": true,
        "aac": true,
        "cast": true,
        "far": s.far.address(),
        "version": env!("CARGO_PKG_VERSION"),
        "timer": s.timers.info(),
        "addrs": nets.iter().map(|n| n.0.to_string()).collect::<Vec<_>>(),
        "macs": nets.iter().filter_map(|n| n.1.clone()).collect::<Vec<_>>(),
    })
}

/// What the tray app shows. The code is only there while pairing is open.
pub fn status(s: &Shared) -> Value {
    let pairing = {
        let mut p = lock(&s.pairing);
        if p.as_ref().is_some_and(|p| p.until <= Instant::now()) {
            *p = None;
        }
        p.as_ref().map(|p| {
            let left = p.until.saturating_duration_since(Instant::now()).as_secs();
            json!({"code": code(s, &p.token), "seconds": left})
        })
    };
    let connected = lock(&s.connected).clone();
    let phones: Vec<Value> = lock(&s.store)
        .phones
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "connected": connected.contains(&p.id),
                "far": p.far.is_some(),
                "way": p.far.as_ref().and_then(|k| s.far.way(k)),
            })
        })
        .collect();
    json!({"ok": true, "version": env!("CARGO_PKG_VERSION"), "pc": pc_info(s), "phones": phones, "pairing": pairing, "far": s.far.status()})
}

pub fn open_pairing(s: &Shared) -> Result<()> {
    let token = store::random(24)?;
    *lock(&s.pairing) = Some(Pairing { token, until: Instant::now() + PAIRING_TIME });
    Ok(())
}

pub fn set_far(s: &Shared, on: bool) -> Result<()> {
    lock(&s.store).set_far(on)?;
    s.far.set(on);
    log(LOG, if on { "far: turned on" } else { "far: turned off" });
    Ok(())
}

pub fn remove_phone(s: &Shared, id: &str) -> Result<()> {
    lock(&s.store).remove(id)?;
    let _ = s.removed.send(id.to_string());
    log(LOG, &format!("removed phone {id}"));
    Ok(())
}

/// The text inside the QR code. Everything in it is URL-safe except the name.
fn code(s: &Shared, token: &str) -> String {
    let addrs: Vec<String> =
        networks().unwrap_or_default().iter().map(|n| n.0.to_string()).collect();
    format!(
        "reach://pair?v=1&a={}&p={}&f={}&t={token}",
        addrs.join(","),
        s.mode.port,
        s.fingerprint
    )
}

/// IPv4 addresses of real networks (those with a gateway first) and the MAC of
/// each network card, which the phone needs to wake the PC.
fn networks() -> Result<Vec<(Ipv4Addr, Option<String>)>> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    let mut size = 32 * 1024u32;
    let mut out = Vec::new();
    unsafe {
        let mut buf;
        loop {
            buf = vec![0u64; size as usize / 8 + 1];
            let r = GetAdaptersAddresses(
                AF_INET.0 as u32,
                GAA_FLAG_INCLUDE_GATEWAYS,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            );
            match r {
                0 => break,
                111 => continue, // the buffer was too small, `size` is updated
                e => return Err(anyhow!("GetAdaptersAddresses {e}")),
            }
        }
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while let Some(a) = p.as_ref() {
            p = a.Next;
            let gateway = !a.FirstGatewayAddress.is_null();
            let desc = a.Description.to_string().unwrap_or_default();
            // Virtual switches without a way out are no use to a phone.
            if a.OperStatus != IfOperStatusUp || !(gateway || desc.contains("Tailscale")) {
                continue;
            }
            let mac = (a.PhysicalAddressLength == 6).then(|| {
                a.PhysicalAddress[..6].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
            });
            let mut u = a.FirstUnicastAddress;
            while let Some(addr) = u.as_ref() {
                u = addr.Next;
                let sa = &*(addr.Address.lpSockaddr as *const SOCKADDR_IN);
                let ip = Ipv4Addr::from(sa.sin_addr.S_un.S_addr.to_ne_bytes());
                if !ip.is_loopback() && !ip.is_link_local() {
                    out.push((gateway, ip, mac.clone()));
                }
            }
        }
    }
    out.sort_by_key(|x| !x.0);
    Ok(out.into_iter().map(|x| (x.1, x.2)).collect())
}
