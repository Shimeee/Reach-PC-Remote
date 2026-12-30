#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! The window and tray icon. It holds no secrets and has no special rights: it
//! asks the service through a pipe, and asks Windows for admin when needed.

mod cast;
mod service;
mod update;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

use serde_json::{json, Value};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// Tests run beside the real one and talk to the development agent.
pub fn dev() -> bool {
    std::env::var_os("REACH_DEV").is_some()
}

/// How Windows starts Reach at sign-in: only the tray icon, no window.
const HIDDEN: &str = "--hidden";

const PIPE: &str = r"\\.\pipe\reach-host";

fn main() {
    let dev = dev();
    let mut app = tauri::Builder::default();
    if !dev {
        // Opening Reach again brings up the window of the one already running.
        app = app.plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|a| a == HIDDEN) {
                show(app);
            }
        }));
    }
    app.plugin(tauri_plugin_updater::Builder::new().build())
        .manage(cast::Cast::default())
        .manage(update::News::default())
        .invoke_handler(tauri::generate_handler![
            status,
            setup,
            start,
            auto,
            update::update,
            pair,
            far,
            remove,
            cast::phone_open,
            cast::phone_send,
            cast::phone_title,
            cast::phone_close,
            cast::phone_shape
        ])
        .setup(move |app| {
            let pipe = if dev { r"\\.\pipe\reach-host-dev" } else { PIPE };
            tauri::async_runtime::spawn(cast::wait_for_phones(app.handle().clone(), pipe));
            tauri::async_runtime::spawn(update::watch(app.handle().clone()));
            if dev {
                if std::env::var_os("REACH_WINDOW").is_some() {
                    show(app.handle());
                }
                return Ok(());
            }
            let open = MenuItem::with_id(app, "open", "Open Reach", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let newer = MenuItem::with_id(app, "update", "Up to date", false, None::<&str>)?;
            *app.state::<update::News>().line.lock().unwrap() = Some(newer.clone());
            TrayIconBuilder::with_id("reach")
                .icon(app.default_window_icon().cloned().ok_or("no icon")?)
                .tooltip("Reach")
                .menu(&Menu::with_items(app, &[&open, &newer, &quit])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    // The window shows how far it is, and what went wrong.
                    "open" | "update" => show(app),
                    "quit" => {
                        // Whoever keeps Reach from starting by itself expects Quit to end it.
                        if service::state().is_some_and(|s| s.running && !s.auto) {
                            let _ = service::stop();
                        }
                        app.exit(0)
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = e
                    {
                        show(tray.app_handle());
                    }
                })
                .build(app)?;
            if service::state().is_some_and(|s| !s.running) {
                let _ = service::start();
            }
            if update::just_happened(app.handle()) || !std::env::args().any(|a| a == HIDDEN) {
                show(app.handle());
            }
            Ok(())
        })
        .on_window_event(|w, e| {
            // Closing the window leaves the tray icon; Quit is in its menu.
            match e {
                WindowEvent::CloseRequested { api, .. } if w.label() == "main" => {
                    api.prevent_close();
                    let _ = w.hide();
                }
                // Closing the phone's window ends what the phone shows.
                WindowEvent::Destroyed if w.label() == cast::LABEL => w.state::<cast::Cast>().closed(),
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("Reach could not start")
        .run(|_, e| {
            // Without any window left there is still the tray icon.
            if let RunEvent::ExitRequested { api, code: None, .. } = e {
                api.prevent_exit();
            }
        });
}

fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Reach")
        .inner_size(420.0, 720.0)
        .min_inner_size(380.0, 560.0)
        .center()
        .build();
}

fn program_files() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or("C:\\Program Files".into()))
        .join("Reach\\reach-host.exe")
}

fn ask(msg: Value) -> Result<Value, String> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE)
        .map_err(|_| "off".to_string())?;
    f.write_all(format!("{msg}\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&f).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

/// `state`: "none" (not set up), "off" (set up, not answering) or "on".
/// `auto`: whether it starts with Windows; null without a service.
#[tauri::command(async)]
fn status(news: tauri::State<update::News>) -> Value {
    let service = service::state();
    let mut v = match ask(json!({"cmd": "status"})) {
        Ok(mut v) => {
            if let Some(code) = v["pairing"]["code"].as_str() {
                v["pairing"]["qr"] = qr(code).into();
            }
            v["state"] = "on".into();
            v["outdated"] = (v["version"] != env!("CARGO_PKG_VERSION")).into();
            v
        }
        Err(_) => json!({"state": if service.is_some() { "off" } else { "none" }}),
    };
    v["stopped"] = service.as_ref().is_some_and(|s| !s.running).into();
    v["auto"] = service.map(|s| s.auto).into();
    v["app"] = env!("CARGO_PKG_VERSION").into();
    v["update"] = news.version().into();
    v
}

/// The QR code as one SVG path, drawn by the page in its own colors.
fn qr(text: &str) -> Value {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L) else {
        return Value::Null;
    };
    let w = code.width();
    let mut d = String::new();
    for (i, c) in code.to_colors().iter().enumerate() {
        if *c == qrcode::Color::Dark {
            d += &format!("M{} {}h1v1h-1z", i % w, i / w);
        }
    }
    json!({"size": w, "path": d})
}

#[tauri::command(async)]
fn setup() -> Result<(), String> {
    let mut exe = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("reach-host.exe");
    if !exe.exists() {
        exe = program_files();
    }
    if !exe.exists() {
        return Err("reach-host.exe is missing next to Reach.exe".into());
    }
    elevated(&exe, "install")
}

#[tauri::command(async)]
fn start() -> Result<(), String> {
    service::start().map_err(|e| e.message())
}

#[tauri::command(async)]
fn auto(on: bool) -> Result<(), String> {
    elevated(&program_files(), if on { "auto on" } else { "auto off" })
}

#[tauri::command(async)]
fn pair() -> Result<(), String> {
    elevated(&program_files(), "pair")
}

/// Opening the PC to the internet needs an administrator; closing it does not.
#[tauri::command(async)]
fn far(on: bool) -> Result<(), String> {
    if on {
        elevated(&program_files(), "far on")
    } else {
        ask(json!({"cmd": "far", "on": false})).map(|_| ())
    }
}

#[tauri::command(async)]
fn remove(id: String) -> Result<(), String> {
    ask(json!({"cmd": "remove", "id": id})).map(|_| ())
}

fn elevated(exe: &std::path::Path, args: &str) -> Result<(), String> {
    unsafe {
        let (file, args, verb) = (HSTRING::from(exe), HSTRING::from(args), HSTRING::from("runas"));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut info).map_err(|_| "Windows did not get your approval.".to_string())?;
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if code == 0 {
            Ok(())
        } else {
            Err("That did not work. Details are in error.log next to reach-host.exe.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    /// Draws the path the way the page does and reads it back like a phone would.
    #[test]
    fn the_code_on_screen_can_be_scanned() {
        let text = format!(
            "reach://pair?v=1&a=192.168.100.200,100.101.102.103&p=47820&f={}&t={}",
            "A".repeat(43),
            "b".repeat(32)
        );
        let qr = super::qr(&text);
        let n = qr["size"].as_u64().unwrap() as usize;
        let mut dark = vec![false; n * n];
        for m in qr["path"].as_str().unwrap().split('M').skip(1) {
            let mut at = m.split('h').next().unwrap().split(' ').map(|v| v.parse::<usize>().unwrap());
            let (x, y) = (at.next().unwrap(), at.next().unwrap());
            dark[y * n + x] = true;
        }
        let (px, edge) = (6, 4);
        let side = (n + 2 * edge) * px;
        let mut img = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            let (x, y) = (x / px, y / px);
            let inside = (edge..n + edge).contains(&x) && (edge..n + edge).contains(&y);
            if inside && dark[(y - edge) * n + x - edge] { 17 } else { 255 }
        });
        let (_, read) = img.detect_grids()[0].decode().unwrap();
        assert_eq!(read, text);
    }
}
