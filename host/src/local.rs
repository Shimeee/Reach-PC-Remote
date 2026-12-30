//! The pipe the tray app talks to. Any signed-in user of this PC may look at the
//! status or remove a phone; only an administrator may let a new phone in.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

use crate::net::{self, Shared, LOG};
use crate::util::{log, Wide};

pub const PIPE: &str = r"\\.\pipe\reach-host";
pub const DEV_PIPE: &str = r"\\.\pipe\reach-host-dev";

pub async fn serve(s: Arc<Shared>) {
    let mut first = true;
    loop {
        match open(s.mode.pipe, first) {
            Ok(pipe) => {
                first = false;
                if pipe.connect().await.is_ok() {
                    let s = s.clone();
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(Duration::from_secs(5), talk(pipe, &s)).await;
                    });
                }
            }
            Err(e) => {
                log(LOG, &format!("local pipe: {e:#}"));
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}

fn open(name: &str, first: bool) -> Result<NamedPipeServer> {
    unsafe {
        // SYSTEM and administrators: everything. Signed-in users: read and write.
        let sddl = Wide::new("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)");
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.ptr(),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: BOOL(0),
        };
        let pipe = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, &mut sa as *mut _ as *mut _);
        let _ = windows::Win32::Foundation::LocalFree(Some(
            windows::Win32::Foundation::HLOCAL(sd.0),
        ));
        Ok(pipe?)
    }
}

async fn talk(pipe: NamedPipeServer, s: &Shared) -> Result<()> {
    let mut pipe = tokio::io::BufReader::new(pipe);
    let mut line = String::new();
    (&mut pipe).take(4096).read_line(&mut line).await?;
    let m: Value = serde_json::from_str(&line)?;
    let reply = match m["cmd"].as_str() {
        Some("status") => net::status(s),
        Some("remove") => {
            net::remove_phone(s, m["id"].as_str().unwrap_or_default())?;
            net::status(s)
        }
        // Closing the way from outside is always allowed, opening it is not.
        Some("far") => {
            let on = m["on"] == true;
            let admin = is_admin(HANDLE(pipe.get_ref().as_raw_handle())).unwrap_or(false);
            if !on || admin || s.mode.dev {
                net::set_far(s, on)?;
                net::status(s)
            } else {
                json!({"ok": false, "why": "admin"})
            }
        }
        Some("pair") => {
            let admin = is_admin(HANDLE(pipe.get_ref().as_raw_handle())).unwrap_or(false);
            if admin || s.mode.dev {
                net::open_pairing(s)?;
                net::status(s)
            } else {
                json!({"ok": false, "why": "admin"})
            }
        }
        _ => json!({"ok": false, "why": "unknown command"}),
    };
    pipe.write_all(format!("{reply}\n").as_bytes()).await?;
    pipe.flush().await?;
    // Wait for the other side to finish reading before the pipe closes.
    let _ = pipe.read(&mut [0u8; 1]).await;
    Ok(())
}

/// Whether the program at the other end runs elevated. Never awaits, so the
/// borrowed identity cannot leak into other work on this thread.
fn is_admin(pipe: HANDLE) -> Result<bool> {
    unsafe {
        ImpersonateNamedPipeClient(pipe)?;
        let mut token = HANDLE::default();
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
        if RevertToSelf().is_err() {
            // Carrying on with someone else's identity would be unsafe.
            std::process::abort();
        }
        opened?;
        let mut sid = [0u64; 9];
        let mut len = size_of_val(&sid) as u32;
        let psid = PSID(sid.as_mut_ptr() as *mut _);
        let mut yes = BOOL(0);
        let r = CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(psid), &mut len)
            .and_then(|_| CheckTokenMembership(Some(token), psid, &mut yes));
        let _ = CloseHandle(token);
        r?;
        Ok(yes.as_bool())
    }
}

/// Client side: one request, one reply.
pub fn request(pipe: &str, line: &str) -> Result<String> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe)
        .context("Reach is not running on this PC")?;
    f.write_all(format!("{line}\n").as_bytes())?;
    let mut out = String::new();
    BufReader::new(&f).read_line(&mut out)?;
    let v: Value = serde_json::from_str(&out).context("no answer")?;
    if v["ok"] != true {
        bail!("refused: {}", v["why"].as_str().unwrap_or("?"));
    }
    Ok(out.trim_end().to_string())
}
