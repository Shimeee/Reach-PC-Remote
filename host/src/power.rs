//! Lock, sleep, restart and shut down.

use anyhow::{Context, Result};
use serde::Deserialize;
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::RemoteDesktop::{WTSDisconnectSession, WTSGetActiveConsoleSessionId};
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

pub fn run(action: Action) -> Result<()> {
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
                // Not forced: an app with unsaved work can still ask about it.
                InitiateSystemShutdownExW(
                    None,
                    None,
                    0,
                    false,
                    restart,
                    SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
                )
                .context("shutdown")?;
            }
        }
        Ok(())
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
