use std::io::Write;
use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// A null-terminated UTF-16 string that stays alive while Windows reads it.
pub struct Wide(Vec<u16>);

impl Wide {
    pub fn new(s: &str) -> Self {
        Wide(s.encode_utf16().chain(Some(0)).collect())
    }
    pub fn ptr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
    pub fn as_mut(&mut self) -> &mut [u16] {
        &mut self.0
    }
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// Appends one line to a log that sits next to the exe. The installed exe is in
/// Program Files, so only administrators can tamper with what SYSTEM writes to.
pub fn log(file: &str, line: &str) {
    let t = unsafe { GetLocalTime() };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(exe_dir().join(file))
    {
        let _ = writeln!(f, "{:02}:{:02}:{:02}.{:03} {line}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
    }
}
