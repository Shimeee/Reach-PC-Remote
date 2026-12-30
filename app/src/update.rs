//! Newer versions come from the project's releases on GitHub. The installer has to
//! carry our signature, so nobody else's file gets run, wherever it came from.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use tauri::menu::MenuItem;
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Default)]
pub struct News {
    found: Mutex<Option<Update>>,
    /// The line in the tray menu.
    pub line: Mutex<Option<MenuItem<Wry>>>,
}

impl News {
    pub fn version(&self) -> Option<String> {
        self.found.lock().unwrap().as_ref().map(|u| u.version.clone())
    }
}

/// Looks now and then every six hours. Without internet it simply tries again later.
pub async fn watch(app: AppHandle) {
    loop {
        let found = look(&app).await;
        let wait = if found.is_ok() { 6 * 3600 } else { 600 };
        if let Ok(Some(u)) = found {
            let news = app.state::<News>();
            if let Some(line) = &*news.line.lock().unwrap() {
                let _ = line.set_text(format!("Update to {}", u.version));
                let _ = line.set_enabled(true);
            }
            if let Some(tray) = app.tray_by_id("reach") {
                let _ = tray.set_tooltip(Some(format!("Reach: version {} is out", u.version)));
            }
            *news.found.lock().unwrap() = Some(u);
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
    }
}

async fn look(app: &AppHandle) -> tauri_plugin_updater::Result<Option<Update>> {
    #[cfg_attr(not(debug_assertions), allow(unused_mut))]
    let mut b = app.updater_builder().timeout(Duration::from_secs(30));
    // Debug builds only: a pretend release on this PC, and a pretend version of this program.
    #[cfg(debug_assertions)]
    if let Some(url) = std::env::var("REACH_UPDATES").ok().and_then(|u| u.parse().ok()) {
        b = b.endpoints(vec![url])?;
        if let Some(mine) = std::env::var("REACH_VERSION").ok().and_then(|v| v.parse().ok()) {
            b = b.version_comparator(move |_, r| r.version > mine);
        }
    }
    b.build()?.check().await
}

/// Downloads the installer, checks the signature and starts it, which ends this program.
#[tauri::command]
pub async fn update(app: AppHandle) -> Result<(), String> {
    let found = app.state::<News>().found.lock().unwrap().clone();
    let Some(mut u) = found else { return Ok(()) };
    // The time limit above is for the small file that names the version.
    u.timeout = None;
    let file = u.download(|_, _| {}, || {}).await.map_err(|e| format!("The update could not be downloaded: {e}"))?;
    if crate::dev() {
        return Err(format!("test: {} bytes with a good signature", file.len()));
    }
    if let Some(note) = note(&app) {
        let _ = std::fs::create_dir_all(note.parent().unwrap_or(&note));
        let _ = std::fs::write(note, &u.version);
    }
    u.install(file).map_err(|e| format!("The update could not be started: {e}"))
}

fn note(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_local_data_dir().ok().map(|d| d.join("updating-to"))
}

/// Whether this is the first start after pressing Update. The installer opens the new
/// version the way the old one was, so without a window if Windows had started that.
pub fn just_happened(app: &AppHandle) -> bool {
    let Some(note) = note(app) else { return false };
    let to = std::fs::read_to_string(&note).unwrap_or_default();
    let _ = std::fs::remove_file(note);
    to == env!("CARGO_PKG_VERSION")
}
