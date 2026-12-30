//! Reaching this PC from outside home, without touching the router.
//!
//! Both sides are known by a public key (iroh). They meet at a public relay
//! server and then find a direct way through both routers; if there is none,
//! the relay goes on passing the packets. It cannot read them, and what runs
//! inside is the same TLS with the same pinned certificate as at home.
//! Off until an administrator of this PC turns it on.

use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use anyhow::Result;
use iroh::endpoint::{presets, Connection, QuicTransportConfig, RecvStream, SendStream};
use iroh::{Endpoint, SecretKey};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{watch, Semaphore};
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsAcceptor;

use crate::net::{self, lock, Shared, LOG};
use crate::util::log;

const ALPN: &[u8] = b"reach/1";
/// The public relays pass about 400 kbit/s. Above that everything queues up for
/// seconds, clicks included. So files get what the picture and the sound leave
/// of this many bytes a second, but at least the smaller number.
const RELAY: usize = 36_000;
const RELAY_LEAST: usize = 5_000;
pub const PICTURE: usize = 22_000;
pub const SOUND: usize = 14_000;

/// What a phone is connected through: the home network or the tunnel.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {
    /// Streams that share a tunnel: higher ones go first.
    fn rank(&self, _: i32) {}
}

impl Io for TcpStream {}

pub struct Duplex(SendStream, RecvStream);

impl Io for Duplex {
    fn rank(&self, n: i32) {
        let _ = self.0.set_priority(n);
    }
}

impl AsyncRead for Duplex {
    fn poll_read(mut self: Pin<&mut Self>, c: &mut Context<'_>, b: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.1), c, b)
    }
}

impl AsyncWrite for Duplex {
    fn poll_write(mut self: Pin<&mut Self>, c: &mut Context<'_>, b: &[u8]) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.0), c, b)
    }
    fn poll_flush(mut self: Pin<&mut Self>, c: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.0), c)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, c: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.0), c)
    }
}

/// One phone's tunnel.
pub struct Tunnel {
    conn: Connection,
    /// The phone's public key, proven by the handshake.
    pub phone: String,
    /// Bytes a second that pictures and sound need on a relay.
    live: AtomicUsize,
    since: Instant,
}

/// Counts as live until dropped.
pub struct Live(Arc<Tunnel>, usize);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.live.fetch_sub(self.1, SeqCst);
    }
}

impl Tunnel {
    /// Whether everything still goes through a relay server.
    pub fn relayed(&self) -> bool {
        !self.conn.paths().iter().any(|p| p.is_selected() && p.is_ip())
    }

    pub fn live(self: &Arc<Self>, need: usize) -> Live {
        self.live.fetch_add(need, SeqCst);
        Live(self.clone(), need)
    }

    /// A new tunnel needs a moment to find the direct way; a picture made for
    /// the relay would only have to start over.
    pub async fn settle(&self) {
        while self.relayed() && self.since.elapsed() < Duration::from_secs(3) {
            sleep(Duration::from_millis(100)).await;
        }
    }

    /// Returns when the kind of way has been another one than `relayed` for a while.
    pub async fn changes(&self, relayed: bool) {
        let mut other = 0;
        while other < 6 {
            sleep(Duration::from_millis(500)).await;
            other = if self.relayed() != relayed { other + 1 } else { 0 };
        }
    }

    /// What pictures and sound leave for files, in bytes a second.
    pub fn left(&self) -> usize {
        RELAY.saturating_sub(self.live.load(SeqCst)).max(RELAY_LEAST)
    }

    /// Waits after `n` bytes were sent, so that a relay never gets more than
    /// `rate` bytes a second.
    pub async fn rest(&self, n: usize, rate: usize) {
        if self.relayed() {
            sleep(Duration::from_secs_f64(n as f64 / rate as f64)).await;
        }
    }
}

#[derive(Default)]
pub struct Far {
    on: watch::Sender<bool>,
    endpoint: Mutex<Option<Endpoint>>,
    tunnels: Mutex<Vec<Arc<Tunnel>>>,
}

impl Far {
    pub fn new(on: bool) -> Self {
        Far { on: watch::channel(on).0, ..Default::default() }
    }

    pub fn set(&self, on: bool) {
        self.on.send_replace(on);
    }

    /// Where a phone finds this PC from outside; null while that is off.
    pub fn address(&self) -> Value {
        match lock(&self.endpoint).as_ref() {
            Some(e) => json!({
                "id": e.id().to_string(),
                "relay": e.addr().relay_urls().next().map(|u| u.to_string()).unwrap_or_default(),
            }),
            None => Value::Null,
        }
    }

    pub fn status(&self) -> Value {
        let ready = lock(&self.endpoint).as_ref().is_some_and(|e| e.addr().relay_urls().next().is_some());
        json!({"on": *self.on.borrow(), "ready": ready})
    }

    /// "direct" or "relay" while the phone with this public key is connected.
    pub fn way(&self, phone: &str) -> Option<&'static str> {
        let all = lock(&self.tunnels);
        let t = all.iter().rev().find(|t| t.phone == phone)?;
        Some(if t.relayed() { "relay" } else { "direct" })
    }
}

/// Opens and closes the way from outside as it is switched on and off.
pub async fn run(s: Arc<Shared>, tls: TlsAcceptor) {
    let mut on = s.far.on.subscribe();
    loop {
        if on.wait_for(|on| *on).await.is_err() {
            return;
        }
        let end = tokio::select! {
            r = serve(&s, &tls) => r,
            _ = on.wait_for(|on| !*on) => Ok(()),
        };
        let was = lock(&s.far.endpoint).take();
        if let Some(e) = was {
            // Ends the tunnels too.
            let _ = timeout(Duration::from_secs(5), e.close()).await;
        }
        match end {
            Ok(()) => log(LOG, "far: closed"),
            Err(e) => {
                log(LOG, &format!("far: {e:#}"));
                sleep(Duration::from_secs(10)).await;
            }
        }
    }
}

async fn serve(s: &Arc<Shared>, tls: &TlsAcceptor) -> Result<()> {
    let key = SecretKey::from_bytes(&lock(&s.store).far_key()?);
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(32u32.into())
        .max_concurrent_uni_streams(0u32.into())
        // What waits here cannot be overtaken by newer, better news.
        .send_window(2 * 1024 * 1024)
        .build();
    let ep = Endpoint::builder(presets::N0)
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .transport_config(transport)
        .bind()
        .await?;
    *lock(&s.far.endpoint) = Some(ep.clone());
    log(LOG, "far: open");
    let strangers = Arc::new(Semaphore::new(16));
    while let Some(incoming) = ep.accept().await {
        let Ok(slot) = strangers.clone().try_acquire_owned() else {
            incoming.ignore();
            continue;
        };
        let (s, tls) = (s.clone(), tls.clone());
        tokio::spawn(async move {
            let Ok(Ok(conn)) = timeout(Duration::from_secs(10), incoming).await else { return };
            drop(slot);
            let phone = conn.remote_id().to_string();
            // Only phones that were connected at home before get to say anything.
            if !lock(&s.store).knows_far(&phone) {
                log(LOG, "far: a stranger was turned away");
                return conn.close(1u32.into(), b"unknown");
            }
            let t = Arc::new(Tunnel { conn, phone, live: AtomicUsize::new(0), since: Instant::now() });
            lock(&s.far.tunnels).push(t.clone());
            tunnel(&s, &tls, &t).await;
            lock(&s.far.tunnels).retain(|x| !Arc::ptr_eq(x, &t));
        });
    }
    Ok(())
}

async fn tunnel(s: &Arc<Shared>, tls: &TlsAcceptor, t: &Arc<Tunnel>) {
    let mut removed = s.removed();
    let streams = async {
        while let Ok((to, from)) = t.conn.accept_bi().await {
            tokio::spawn(net::serve(Box::new(Duplex(to, from)), "far".into(), Some(t.clone()), tls.clone(), s.clone(), None));
        }
    };
    let gone = async {
        while removed.recv().await.is_ok() {
            if !lock(&s.store).knows_far(&t.phone) {
                return;
            }
        }
    };
    let ways = async {
        t.settle().await;
        loop {
            let relayed = t.relayed();
            log(LOG, if relayed { "far: through a relay" } else { "far: direct" });
            t.changes(relayed).await;
        }
    };
    tokio::select! { _ = streams => (), _ = gone => (), _ = ways => () }
    t.conn.close(0u32.into(), b"");
}
