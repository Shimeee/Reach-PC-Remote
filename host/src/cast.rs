//! A phone shows its own screen on this PC. The agent only introduces the two
//! ends to each other: the phone's connection and the Reach window, which waits
//! at the local pipe. What they say to each other is described in ui/phone.js.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use serde_json::json;
use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::time::timeout;

use crate::net::{json_frame, lock, Shared, Stream, LOG};
use crate::util::log;

/// A phone's connection on its way to the window, with the phone's name.
struct Visit {
    phone: Stream,
    name: String,
    id: String,
    /// Dropped when the visit is over.
    _done: oneshot::Sender<()>,
}

#[derive(Default)]
pub struct Cast {
    /// Where the window waits for a phone.
    place: Mutex<Option<mpsc::Sender<Visit>>>,
    /// The phone that is here, and how to end its visit.
    here: Mutex<Option<(String, Arc<Notify>)>>,
}

/// The window's side: waits for one phone, then connects the two.
pub async fn window(mut pipe: BufReader<NamedPipeServer>, s: &Shared) -> Result<()> {
    let (tx, mut rx) = mpsc::channel(1);
    // The newest window takes the place: it belongs to whoever sits here now,
    // an older one may belong to a user who was switched away.
    *lock(&s.cast.place) = Some(tx);
    let mut byte = [0u8; 1];
    let visit = tokio::select! {
        v = rx.recv() => v,
        // The window says nothing before a phone is there, so this is its end.
        _ = pipe.read(&mut byte) => None,
    };
    let Some(mut v) = visit else { return Ok(()) };
    // One phone at a time.
    drop(rx);
    let again = Arc::new(Notify::new());
    *lock(&s.cast.here) = Some((v.id.clone(), again.clone()));
    let mut removed = s.removed();
    if !lock(&s.store).phones.iter().any(|p| p.id == v.id) {
        return Ok(());
    }
    pipe.write_all(&json_frame(&json!({"t": "phone", "name": v.name}))).await?;
    let gone = async { while removed.recv().await.is_ok_and(|g| g != v.id) {} };
    tokio::select! {
        // Either side hanging up ends it, which is no error.
        _ = copy_bidirectional(&mut v.phone, &mut pipe) => {}
        _ = gone => {}
        _ = again.notified() => {}
    }
    Ok(())
}

/// The phone's side: finds the window and stays until the visit is over.
pub async fn phone(mut stream: Stream, id: &str, s: &Shared) -> Result<()> {
    // A phone that lost its connection may be back before the old one is
    // known to be dead.
    if let Some((_, again)) = lock(&s.cast.here).as_ref().filter(|h| h.0 == id) {
        again.notify_one();
    }
    // The window then needs a moment to wait again.
    for _ in 0..20 {
        let place = lock(&s.cast.place).clone();
        if let Some(place) = place.filter(|p| !p.is_closed()) {
            let name = lock(&s.store).phones.iter().find(|p| p.id == id).map(|p| p.name.clone());
            let (tx, over) = oneshot::channel();
            match place.try_send(Visit { phone: stream, name: name.unwrap_or_default(), id: id.into(), _done: tx }) {
                Ok(()) => {
                    log(LOG, "cast: a phone shows its screen");
                    let _ = over.await;
                    log(LOG, "cast: over");
                    return Ok(());
                }
                Err(e) => stream = e.into_inner().phone,
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    log(LOG, "cast: no window to show it in");
    timeout(Duration::from_secs(5), async {
        stream.write_all(&json_frame(&json!({"t": "error", "why": "window"}))).await?;
        stream.shutdown().await
    })
    .await??;
    Ok(())
}
