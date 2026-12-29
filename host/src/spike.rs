//! Proves that the service design can see and point at the sign-in screen and
//! UAC prompts. Nothing is clicked or typed; no picture is saved.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use windows::Win32::Foundation::*;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::capture::Capturer;
use crate::desktop::{self, InputDesktop};
use crate::util::{log, Wide};

const SERVICE: &str = "ReachSpike";
const LOG: &str = "spike.log";

fn install_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or("C:\\Program Files".into()))
        .join("Reach Spike")
}

// ---- agent side (SYSTEM, in the user's session) ----

pub fn agent() -> Result<()> {
    log(LOG, "agent up");
    let mut last = String::new();
    loop {
        let name = desktop::current_name().unwrap_or_else(|| "none".into());
        if name != last {
            last = name;
            // Let the new desktop draw itself first.
            std::thread::sleep(Duration::from_millis(900));
            // A new thread each time: attaching needs one without windows.
            let line = std::thread::spawn(check)
                .join()
                .unwrap_or_else(|_| "FAIL check crashed".into());
            log(LOG, &line);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn check() -> String {
    let desk = match InputDesktop::attach() {
        Ok(d) => d,
        Err(e) => return format!("FAIL attach: {e:#}"),
    };
    let picture = match look() {
        Ok(s) => format!("picture OK ({s})"),
        Err(e) => format!("picture FAIL ({e:#})"),
    };
    let mouse = match nudge() {
        Ok(()) => "mouse OK".to_string(),
        Err(e) => format!("mouse FAIL ({e:#})"),
    };
    format!("desktop={} | {picture} | {mouse}", desk.name)
}

fn look() -> Result<String> {
    let start = Instant::now();
    let mut cap = Capturer::new()?;
    let (w, h) = (cap.width as usize, cap.height as usize);
    while start.elapsed() < Duration::from_secs(4) {
        let lit = cap.read(200, |px, pitch| {
            let mut lit = 0usize;
            let mut total = 0usize;
            for y in (0..h).step_by(8) {
                for x in (0..w).step_by(8) {
                    let i = y * pitch + x * 4;
                    total += 1;
                    lit += px[i..i + 3].iter().any(|&c| c > 12) as usize;
                }
            }
            lit * 100 / total.max(1)
        })?;
        match lit {
            Some(p) if p > 0 => {
                return Ok(format!(
                    "{w}x{h}, {p}% not black, {} ms, {}",
                    start.elapsed().as_millis(),
                    cap.adapter
                ))
            }
            _ => {}
        }
    }
    bail!("only black or no frames for 4 seconds")
}

fn nudge() -> Result<()> {
    unsafe {
        let mut before = POINT::default();
        GetCursorPos(&mut before)?;
        // Toward the middle of the screen, so an edge cannot swallow the move.
        let dx = if before.x > GetSystemMetrics(SM_CXSCREEN) / 2 { -3 } else { 3 };
        send_move(dx)?;
        std::thread::sleep(Duration::from_millis(60));
        let mut after = POINT::default();
        GetCursorPos(&mut after)?;
        send_move(-dx)?;
        if after.x == before.x {
            bail!("the pointer did not move");
        }
        Ok(())
    }
}

unsafe fn send_move(dx: i32) -> Result<()> {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() },
        },
    };
    if SendInput(&[input], size_of::<INPUT>() as i32) != 1 {
        bail!("SendInput was blocked: {}", windows::core::Error::from_thread());
    }
    Ok(())
}

// ---- elevated helpers ----

pub fn install() -> Result<()> {
    let dir = install_dir();
    std::fs::create_dir_all(&dir)?;
    let exe = dir.join("reach-host.exe");
    std::fs::copy(std::env::current_exe()?, &exe)?;
    unsafe {
        let scm = OpenSCManagerW(None, None, SC_MANAGER_CREATE_SERVICE)?;
        let name = Wide::new(SERVICE);
        let shown = Wide::new("Reach test (temporary)");
        let cmd = Wide::new(&format!("\"{}\" service", exe.display()));
        let svc = CreateServiceW(
            scm,
            name.ptr(),
            shown.ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_DEMAND_START,
            SERVICE_ERROR_NORMAL,
            cmd.ptr(),
            None,
            None,
            None,
            None,
            None,
        )
        .context("CreateService")?;
        let started = StartServiceW(svc, None);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        started.context("StartService")
    }
}

/// Stops and deletes the temporary service, hands the log back, removes the folder.
pub fn remove(log_out: &Path) -> Result<()> {
    unsafe {
        let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
        let name = Wide::new(SERVICE);
        if let Ok(svc) = OpenServiceW(scm, name.ptr(), SERVICE_ALL_ACCESS) {
            let mut st = SERVICE_STATUS::default();
            let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
            for _ in 0..40 {
                let _ = QueryServiceStatus(svc, &mut st);
                if st.dwCurrentState == SERVICE_STOPPED {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            DeleteService(svc).context("DeleteService")?;
            let _ = CloseServiceHandle(svc);
        }
        let _ = CloseServiceHandle(scm);
    }
    let dir = install_dir();
    let mut all = String::new();
    for f in [LOG, crate::service::LOG] {
        all += &format!("== {f}\n");
        all += &std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    }
    std::fs::write(log_out, all)?;
    for _ in 0..20 {
        if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    bail!("could not remove {}", dir.display())
}

// ---- what the user runs, not elevated ----

pub fn guide() -> Result<()> {
    let out = std::env::current_dir()?.join("spike-result.log");
    println!("Reach test: can it see the sign-in screen and admin prompts?");
    println!("It installs a temporary service and removes it at the end.\n");
    println!("1) Accept the admin prompt that opens now.");
    elevate("spike-install").context("the temporary service was not installed")?;
    std::thread::sleep(Duration::from_secs(3));
    println!("2) Press Win+L, wait 5 seconds, then sign in again.");
    println!("   Then come back here and press Enter.");
    std::io::stdin().read_line(&mut String::new())?;
    println!("3) Another admin prompt opens now. Wait 5 seconds BEFORE you accept it.");
    elevate(&format!("spike-remove \"{}\"", out.display()))
        .context("the temporary service may still be installed")?;
    println!("\nDone, the temporary service is gone. Result:\n");
    println!("{}", std::fs::read_to_string(&out)?);
    println!("Press Enter to close.");
    std::io::stdin().read_line(&mut String::new())?;
    Ok(())
}

fn elevate(args: &str) -> Result<()> {
    unsafe {
        let exe = Wide::new(&std::env::current_exe()?.display().to_string());
        let args = Wide::new(args);
        let verb = Wide::new("runas");
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: verb.ptr(),
            lpFile: exe.ptr(),
            lpParameters: args.ptr(),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut info).context("admin prompt declined")?;
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if code != 0 {
            bail!("step failed with code {code}");
        }
        Ok(())
    }
}
