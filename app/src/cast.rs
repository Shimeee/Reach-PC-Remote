//! The window that shows a phone's screen. Reach waits at the service's pipe;
//! when a phone starts to show its screen, the window opens by itself. Frames
//! pass through here untouched in both directions; ui/phone.js knows them.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request};
use tauri::{AppHandle, LogicalSize, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::io::{split, AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::ClientOptions;
use tokio::sync::{mpsc, watch};
use tokio::time::{interval, sleep, timeout};

pub const LABEL: &str = "phone";
/// Below the picture: Back, Home and so on.
const BAR: f64 = 48.0;
const LARGEST: usize = 8 << 20;

type Page = Channel<InvokeResponseBody>;

pub struct Cast {
    /// Where to send what the page says, while a phone is here.
    out: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    page: watch::Sender<Option<Page>>,
}

impl Default for Cast {
    fn default() -> Self {
        Self { out: Mutex::new(None), page: watch::channel(None).0 }
    }
}

impl Cast {
    fn out(&self) -> MutexGuard<'_, Option<mpsc::UnboundedSender<Vec<u8>>>> {
        self.out.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn say(&self, frame: Vec<u8>) {
        if let Some(out) = &*self.out() {
            let _ = out.send(frame);
        }
    }

    /// The window is gone, so the phone must not go on showing its screen.
    pub fn closed(&self) {
        self.page.send_replace(None);
        self.say(json(r#"{"t":"stop"}"#));
        // Lets the message out, then ends the visit.
        *self.out() = None;
    }
}

fn json(text: &str) -> Vec<u8> {
    let mut f = (text.len() as u32 + 1).to_be_bytes().to_vec();
    f.push(1);
    f.extend(text.as_bytes());
    f
}

pub async fn wait_for_phones(app: AppHandle, pipe: &'static str) {
    loop {
        // An older service says "unknown command"; it may be updated any time.
        let _ = visit(&app, pipe).await;
        *app.state::<Cast>().out() = None;
        sleep(Duration::from_millis(500)).await;
    }
}

async fn visit(app: &AppHandle, pipe: &str) -> std::io::Result<()> {
    let refused = || std::io::Error::other("refused");
    let mut pipe = match ClientOptions::new().open(pipe) {
        Ok(p) => p,
        Err(e) => {
            sleep(Duration::from_secs(2)).await;
            return Err(e);
        }
    };
    pipe.write_all(b"{\"cmd\":\"cast\"}\n").await?;
    let first = match next(&mut pipe).await {
        Ok(f) if f[0] == 1 => f,
        _ => {
            sleep(Duration::from_secs(3)).await;
            return Err(refused());
        }
    };

    let cast = app.state::<Cast>();
    let (tx, mut out) = mpsc::unbounded_channel();
    *cast.out() = Some(tx);
    open(app).map_err(std::io::Error::other)?;
    let mut page = cast.page.subscribe();
    let page = timeout(Duration::from_secs(20), page.wait_for(|p| p.is_some()))
        .await
        .map_err(|_| refused())?
        .map_err(|_| refused())?
        .clone()
        .ok_or_else(refused)?;
    let tell = |f: Vec<u8>| page.send(InvokeResponseBody::Raw(f)).map_err(std::io::Error::other);
    tell(first)?;

    let (mut from, mut to) = split(pipe);
    let read = async {
        // The phone answers a ping every two seconds, so silence means it is gone.
        while let Ok(f) = timeout(Duration::from_secs(8), next(&mut from)).await {
            // With the window closed this goes on until the phone heard about it.
            let _ = tell(f?);
        }
        Err::<(), _>(refused())
    };
    let write = async {
        let mut tick = interval(Duration::from_secs(2));
        loop {
            let f = tokio::select! {
                f = out.recv() => f,
                _ = tick.tick() => Some(json(r#"{"t":"ping"}"#)),
            };
            // Closed by `closed`. The phone now hangs up, which ends the reading.
            let Some(f) = f else {
                sleep(Duration::from_secs(3)).await;
                return Ok(());
            };
            to.write_all(&f).await?;
        }
    };
    let end = tokio::select! { r = read => r, r = write => r };
    let _ = tell(json(r#"{"t":"gone"}"#).split_off(4));
    end
}

/// One frame: its kind, then what it carries.
async fn next(from: &mut (impl AsyncReadExt + Unpin)) -> std::io::Result<Vec<u8>> {
    let n = from.read_u32().await? as usize;
    if n == 0 || n > LARGEST {
        return Err(std::io::Error::other("not a frame"));
    }
    let mut f = vec![0; n];
    from.read_exact(&mut f).await?;
    Ok(f)
}

fn open(app: &AppHandle) -> tauri::Result<()> {
    // Still there after a lost connection: it stays as it is, even minimized,
    // and does not take the keyboard from another program.
    if app.get_webview_window(LABEL).is_some() {
        return Ok(());
    }
    let w = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("phone.html".into()))
        .title("Phone")
        .inner_size(400.0, 780.0)
        .min_inner_size(260.0, 260.0)
        .center()
        .focused(!crate::dev())
        .build()?;
    // Nor do tests take it from whoever works here.
    if crate::dev() { Ok(()) } else { w.set_focus() }
}

/// The page is ready for frames.
#[tauri::command]
pub fn phone_open(cast: State<Cast>, page: Page) {
    cast.page.send_replace(Some(page));
}

/// A finished frame from the page, on its way to the phone.
#[tauri::command]
pub fn phone_send(cast: State<Cast>, request: Request) {
    if let InvokeBody::Raw(f) = request.body() {
        cast.say(f.clone());
    }
}

#[tauri::command]
pub fn phone_title(window: WebviewWindow, name: String) {
    let _ = window.set_title(&name);
}

#[tauri::command]
pub fn phone_close(window: WebviewWindow) {
    let _ = window.close();
}

/// Gives the window the shape of the phone's screen, about as big as before.
#[tauri::command]
pub fn phone_shape(window: WebviewWindow, width: f64, height: f64) -> Result<(), String> {
    let go = || -> tauri::Result<()> {
        if window.is_maximized()? || window.is_fullscreen()? || !(width > 0.0 && height > 0.0) {
            return Ok(());
        }
        let scale = window.scale_factor()?;
        let now = window.inner_size()?.to_logical::<f64>(scale);
        let mut room = (1000.0, 700.0);
        if let Some(m) = window.current_monitor()? {
            let area = m.work_area().size.to_logical::<f64>(scale);
            room = (area.width - 40.0, area.height - 60.0 - BAR);
        }
        let long = now.width.max(now.height - BAR) / width.max(height);
        let by = long.min(room.0 / width).min(room.1 / height);
        window.set_size(LogicalSize::new(width * by, height * by + BAR))
    };
    go().map_err(|e| e.to_string())
}

