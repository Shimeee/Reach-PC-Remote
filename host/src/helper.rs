//! Starts `reach-host user` as the person who is signed in and passes frames
//! between it and one phone connection. Files and the clipboard are only ever
//! touched there, with that person's rights and never as SYSTEM.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::Once;

use anyhow::{Context, Result};
use tokio::sync::mpsc::{channel, Receiver, Sender};
use windows::core::PWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows::Win32::System::Threading::*;

use crate::net::LOG;
use crate::util::{log, Wide};

pub struct Helper {
    pub to: Sender<Vec<u8>>,
    pub from: Receiver<Vec<u8>>,
}

/// Fails when nobody is signed in. Ends when both channels are dropped.
pub fn start(dev: Option<&Path>) -> Result<Helper> {
    let (mut stdin, mut stdout) = match dev {
        Some(dir) => plain(dir)?,
        None => unsafe { as_user()? },
    };
    // Small on purpose: what waits here would be a wrong progress on the phone.
    let (to, mut inbox) = channel::<Vec<u8>>(4);
    let (outbox, from) = channel::<Vec<u8>>(4);
    std::thread::spawn(move || {
        while let Some(b) = inbox.blocking_recv() {
            if stdin.write_all(&b).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n @ 1..) = stdout.read(&mut buf) {
            if outbox.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    Ok(Helper { to, from })
}

fn plain(dir: &Path) -> Result<(File, File)> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(std::env::current_exe()?)
        .args(["user", "--dev"])
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let i: OwnedHandle = c.stdin.take().context("stdin")?.into();
    let o: OwnedHandle = c.stdout.take().context("stdout")?.into();
    Ok((i.into(), o.into()))
}

struct Closing(HANDLE);
impl Drop for Closing {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Returns the end the child gets and the end that stays here.
unsafe fn pipe(child_reads: bool) -> Result<(Closing, File)> {
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    CreatePipe(&mut r, &mut w, None, 256 * 1024)?;
    let (theirs, ours) = if child_reads { (r, w) } else { (w, r) };
    let ours = File::from_raw_handle(ours.0);
    let theirs = Closing(theirs);
    SetHandleInformation(theirs.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
    Ok((theirs, ours))
}

unsafe fn as_user() -> Result<(File, File)> {
    let mut token = HANDLE::default();
    WTSQueryUserToken(WTSGetActiveConsoleSessionId(), &mut token).context("nobody is signed in")?;
    let token = Closing(token);
    let (stdin, ours_in) = pipe(true)?;
    let (stdout, ours_out) = pipe(false)?;

    // Only these two: another helper started at the same moment must not keep
    // this one's pipes open.
    let handles = [stdin.0, stdout.0];
    let mut size = 0;
    let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
    let mut space = vec![0u64; size.div_ceil(8)];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(space.as_mut_ptr() as *mut c_void);
    InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
    UpdateProcThreadAttribute(
        list,
        0,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
        Some(handles.as_ptr() as *const c_void),
        size_of_val(&handles),
        None,
        None,
    )?;

    let mut env = std::ptr::null_mut();
    CreateEnvironmentBlock(&mut env, Some(token.0), false)?;
    let mut cmd = Wide::new(&format!("\"{}\" user", std::env::current_exe()?.display()));
    let mut desktop = Wide::new("winsta0\\default");
    let si = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut().as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: stdin.0,
            hStdOutput: stdout.0,
            ..Default::default()
        },
        lpAttributeList: list,
    };
    let mut pi = PROCESS_INFORMATION::default();
    let made = CreateProcessAsUserW(
        Some(token.0),
        None,
        Some(PWSTR(cmd.as_mut().as_mut_ptr())),
        None,
        None,
        true,
        CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
        Some(env),
        None,
        &si.StartupInfo,
        &mut pi,
    );
    DeleteProcThreadAttributeList(list);
    let _ = DestroyEnvironmentBlock(env);
    made.context("start the helper")?;
    let _ = CloseHandle(pi.hThread);
    let process = Closing(pi.hProcess);
    static ONCE: Once = Once::new();
    ONCE.call_once(|| match rights(process.0) {
        Ok(r) => log(LOG, &format!("files: the helper runs with {r}")),
        Err(e) => log(LOG, &format!("files: rights unknown: {e:#}")),
    });
    Ok((ours_in, ours_out))
}

/// For the log: proof that the helper is not SYSTEM.
unsafe fn rights(process: HANDLE) -> Result<String> {
    let mut token = HANDLE::default();
    OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
    let token = Closing(token);
    let mut buf = [0u64; 32];
    let mut n = 0;
    let room = size_of_val(&buf) as u32;
    GetTokenInformation(token.0, TokenIntegrityLevel, Some(buf.as_mut_ptr() as *mut c_void), room, &mut n)?;
    let sid = (*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
    let level = *GetSidSubAuthority(sid, *GetSidSubAuthorityCount(sid) as u32 - 1);
    GetTokenInformation(token.0, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), room, &mut n)?;
    let system = IsWellKnownSid((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, WinLocalSystemSid).as_bool();
    let who = if system { "SYSTEM" } else { "the user's" };
    Ok(match level {
        0x2000 => format!("{who} normal rights"),
        0x3000 => format!("{who} administrator rights"),
        l => format!("{who} rights, level {l:#x}"),
    })
}
