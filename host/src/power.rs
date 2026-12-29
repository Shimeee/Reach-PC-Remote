//! Lock, sleep, restart and shut down.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::RemoteDesktop::{WTSDisconnectSession, WTSGetActiveConsoleSessionId};
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

/// Windows refuses to end a locked session unless it is forced.
#[derive(Debug)]
pub struct Locked;

impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the PC is locked")
    }
}

impl std::error::Error for Locked {}

#[derive(Clone, Copy, PartialEq)]
pub enum Awake {
    No,
    /// A transfer is running; the screen may turn off.
    System,
    Screen,
}

/// While a phone is connected the PC stays awake with its screen on. After being
/// woken over the network Windows would otherwise go back to sleep in 2 minutes.
pub fn stay_awake(connected: std::sync::mpsc::Receiver<Awake>) {
    // The setting belongs to the thread that made it, so this one stays around.
    std::thread::spawn(move || {
        for on in connected {
            let extra = match on {
                Awake::No => EXECUTION_STATE(0),
                Awake::System => ES_SYSTEM_REQUIRED,
                Awake::Screen => ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
            };
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | extra) };
        }
    });
}

/// With a `wait`, Windows tells whoever is at the PC and counts down that many seconds.
pub fn run(action: Action, force: bool, wait: u32) -> Result<()> {
    unsafe {
        match action {
            Action::Lock => {
                // LockWorkStation is refused when no user desktop is showing.
                if LockWorkStation().is_err() {
                    WTSDisconnectSession(None, WTSGetActiveConsoleSessionId(), false)
                        .context("lock")?;
                }
            }
            Action::Sleep => {
                allow_shutdown()?;
                // Suspend blocks until the PC wakes up again.
                std::thread::spawn(|| {
                    let _ = SetSuspendState(false, false, false);
                });
            }
            Action::Restart | Action::Shutdown => {
                allow_shutdown()?;
                let restart = matches!(action, Action::Restart);
                // Without force an app with unsaved work can still ask about it.
                let r = InitiateSystemShutdownExW(
                    None,
                    if wait > 0 { w!("The timer set from your phone is up.") } else { PCWSTR::null() },
                    wait,
                    force,
                    restart,
                    SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
                );
                if r.as_ref().is_err_and(|e| e.code() == ERROR_MACHINE_LOCKED.to_hresult()) {
                    return Err(Locked.into());
                }
                r.context("shutdown")?;
            }
        }
        Ok(())
    }
}

/// Stops a countdown that Windows has already started.
pub fn stop_countdown() -> Result<()> {
    unsafe {
        allow_shutdown()?;
        AbortSystemShutdownW(None).context("stop the countdown")
    }
}

unsafe fn allow_shutdown() -> Result<()> {
    let mut token = HANDLE::default();
    OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)?;
    let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
    tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    let r = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut tp.Privileges[0].Luid)
        .and_then(|_| AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None));
    let _ = CloseHandle(token);
    r.context("shutdown privilege")
}
