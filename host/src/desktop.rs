//! Follows the desktop that currently receives input: "Default" for normal use,
//! "Winlogon" for the sign-in screen and for UAC prompts.

use anyhow::{Context, Result};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::GetCurrentThreadId;

pub struct InputDesktop {
    handle: HDESK,
    previous: Option<HDESK>,
    pub name: String,
}

impl InputDesktop {
    /// Attaches the calling thread to the current input desktop. The thread must
    /// not own any windows or hooks.
    pub fn attach() -> Result<Self> {
        unsafe {
            // GENERIC_ALL: capture and SendInput both need broad rights here.
            let handle = OpenInputDesktop(
                DESKTOP_CONTROL_FLAGS(0),
                false,
                DESKTOP_ACCESS_FLAGS(0x1000_0000),
            )
            .context("OpenInputDesktop")?;
            let previous = GetThreadDesktop(GetCurrentThreadId()).ok();
            let desk = InputDesktop { handle, previous, name: name_of(handle) };
            SetThreadDesktop(handle).context("SetThreadDesktop")?;
            Ok(desk)
        }
    }
}

impl Drop for InputDesktop {
    fn drop(&mut self) {
        // A desktop cannot be closed while the thread is attached to it.
        unsafe {
            if let Some(previous) = self.previous {
                let _ = SetThreadDesktop(previous);
            }
            let _ = CloseDesktop(self.handle);
        }
    }
}

/// Name of the desktop that has input right now, without attaching to it.
pub fn current_name() -> Option<String> {
    unsafe {
        let h = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS).ok()?;
        let name = name_of(h);
        let _ = CloseDesktop(h);
        Some(name)
    }
}

unsafe fn name_of(h: HDESK) -> String {
    let mut buf = [0u16; 128];
    let mut needed = 0u32;
    let ok = GetUserObjectInformationW(
        HANDLE(h.0),
        UOI_NAME,
        Some(buf.as_mut_ptr() as *mut _),
        (buf.len() * 2) as u32,
        Some(&mut needed),
    );
    if ok.is_err() {
        return "?".into();
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}
