//! Installing and removing the service. Both need administrator rights.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, ERROR_FILE_NOT_FOUND, ERROR_SERVICE_EXISTS, ERROR_SUCCESS, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Services::*;

use crate::net::PORT;
use crate::util::Wide;

const SERVICE: &str = "Reach";
const RULE: &str = "Reach";
/// This file in the data folder means: do not start with Windows. It outlives a reinstall.
const BY_HAND: &str = "by-hand";
/// Where the installer notes the folder of Reach.exe.
const INSTALLED: &str = r"Software\Shimeee\Reach";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Windows' usual rights, and signed-in people may also start and stop Reach (RP, WP).
/// Never DC for them: it would let them choose what SYSTEM runs.
const RIGHTS: &str = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPWPLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)";

/// Program Files: other programs cannot swap what SYSTEM runs from there.
fn install_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or("C:\\Program Files".into()))
        .join("Reach")
}

pub fn install() -> Result<()> {
    let dir = install_dir();
    std::fs::create_dir_all(&dir)?;
    stop()?;
    let exe = dir.join("reach-host.exe");
    let from = std::env::current_exe()?;
    if from != exe {
        copy(&from, &exe)?;
    }
    protect_data(&dir.join("data"))?;
    firewall(&exe)?;
    create(&exe)?;
    // An update keeps what was chosen before.
    auto(!by_hand().exists())
}

/// `data`: also the keys and the paired phones. Without it they are there again after
/// the next installation, which an update relies on.
pub fn uninstall(data: bool) -> Result<()> {
    stop()?;
    with_service(DELETE_AND_QUERY, |svc| unsafe { DeleteService(svc).context("DeleteService") })?;
    let _ = netsh(&["advfirewall", "firewall", "delete", "rule", &format!("name={RULE}")]);
    with_tray(false)?;
    let dir = install_dir();
    // Only our own files; anything else someone put there stays.
    for f in ["reach-host.exe", "service.log", "agent.log", "error.log"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    if !data {
        return Ok(());
    }
    for f in ["cert.der", "private.key", "phones.json", "timer.json", "settings.json", "far.key", BY_HAND] {
        let _ = std::fs::remove_file(dir.join("data").join(f));
    }
    let _ = std::fs::remove_dir(dir.join("data"));
    let _ = std::fs::remove_dir(&dir);
    Ok(())
}

/// With Windows: the service and the tray icon start by themselves. Otherwise both
/// wait until someone opens Reach.
pub fn auto(on: bool) -> Result<()> {
    let start = if on { SERVICE_AUTO_START } else { SERVICE_DEMAND_START };
    with_service(SERVICE_CHANGE_CONFIG, |svc| unsafe {
        let same = SERVICE_NO_CHANGE;
        ChangeServiceConfigW(svc, ENUM_SERVICE_TYPE(same), start, SERVICE_ERROR(same), None, None, None, None, None, None, None)
            .context("ChangeServiceConfig")
    })?;
    if on {
        let _ = std::fs::remove_file(by_hand());
    } else {
        std::fs::write(by_hand(), "")?;
    }
    with_tray(on)
}

fn by_hand() -> PathBuf {
    install_dir().join("data").join(BY_HAND)
}

/// The tray icon at every sign-in. Only an installed Reach.exe has a fixed place.
fn with_tray(on: bool) -> Result<()> {
    let (run, name) = (Wide::new(RUN), Wide::new("Reach"));
    let app = installed_app().filter(|_| on);
    let done = unsafe {
        match app {
            Some(app) => {
                let line: Vec<u16> = format!("\"{}\" --hidden\0", app.display()).encode_utf16().collect();
                RegSetKeyValueW(HKEY_LOCAL_MACHINE, run.ptr(), name.ptr(), REG_SZ.0, Some(line.as_ptr() as *const _), line.len() as u32 * 2)
            }
            None => RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, run.ptr(), name.ptr()),
        }
    };
    if done != ERROR_SUCCESS && done != ERROR_FILE_NOT_FOUND {
        done.ok().context("the entry that starts the tray icon")?;
    }
    Ok(())
}

fn installed_app() -> Option<PathBuf> {
    let key = Wide::new(INSTALLED);
    let mut buf = [0u16; 1024];
    let mut len = size_of_val(&buf) as u32;
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.ptr(), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
    };
    let app = PathBuf::from(String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)])).join("Reach.exe");
    (read == ERROR_SUCCESS && app.exists()).then_some(app)
}

const DELETE_AND_QUERY: u32 = 0x0001_0000 | SERVICE_QUERY_STATUS;

/// The old exe stays locked for a moment after the service stops.
fn copy(from: &Path, to: &Path) -> Result<()> {
    let mut last = None;
    for _ in 0..20 {
        match std::fs::copy(from, to) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(last.unwrap()).context("copy reach-host.exe")
}

/// Keys and paired phones: SYSTEM and administrators only.
fn protect_data(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    // Well-known ids instead of names, which differ between Windows languages.
    run(Command::new(system32("icacls.exe")).arg(dir).args([
        "/inheritance:r",
        "/grant:r",
        "*S-1-5-18:(OI)(CI)F",
        "*S-1-5-32-544:(OI)(CI)F",
    ]))
}

/// Home (private) networks only, so a cafe Wi-Fi never sees the port.
fn firewall(exe: &Path) -> Result<()> {
    let _ = netsh(&["advfirewall", "firewall", "delete", "rule", &format!("name={RULE}")]);
    netsh(&[
        "advfirewall",
        "firewall",
        "add",
        "rule",
        &format!("name={RULE}"),
        "dir=in",
        "action=allow",
        "protocol=TCP",
        &format!("localport={PORT}"),
        "profile=private",
        &format!("program={}", exe.display()),
    ])
}

fn netsh(args: &[&str]) -> Result<()> {
    run(Command::new(system32("netsh.exe")).args(args))
}

fn system32(exe: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into()))
        .join("System32")
        .join(exe)
}

fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd.output()?;
    if !out.status.success() {
        bail!(
            "{} failed: {}",
            cmd.get_program().to_string_lossy(),
            String::from_utf8_lossy(&out.stdout).trim()
        );
    }
    Ok(())
}

fn create(exe: &Path) -> Result<()> {
    unsafe {
        let scm = OpenSCManagerW(None, None, SC_MANAGER_CREATE_SERVICE)?;
        let name = Wide::new(SERVICE);
        let shown = Wide::new("Reach");
        let cmd = Wide::new(&format!("\"{}\" service", exe.display()));
        let made = CreateServiceW(
            scm,
            name.ptr(),
            shown.ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            cmd.ptr(),
            None,
            None,
            None,
            None,
            None,
        );
        let svc = match made {
            Ok(s) => s,
            Err(e) if e.code() == ERROR_SERVICE_EXISTS.to_hresult() => {
                OpenServiceW(scm, name.ptr(), SERVICE_ALL_ACCESS)?
            }
            Err(e) => return Err(e).context("CreateService"),
        };
        allow_starting(svc)?;
        let mut about =
            Wide::new("Lets your paired phones see and control this PC, also at the sign-in screen.");
        let d = SERVICE_DESCRIPTIONW { lpDescription: windows::core::PWSTR(about.as_mut().as_mut_ptr()) };
        let _ = ChangeServiceConfig2W(svc, SERVICE_CONFIG_DESCRIPTION, Some(&d as *const _ as *const _));
        // If it ever crashes, Windows starts it again after 3 seconds.
        let mut act = [SC_ACTION { Type: SC_ACTION_RESTART, Delay: 3000 }; 3];
        let fail = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 3600,
            cActions: act.len() as u32,
            lpsaActions: act.as_mut_ptr(),
            ..Default::default()
        };
        let _ = ChangeServiceConfig2W(svc, SERVICE_CONFIG_FAILURE_ACTIONS, Some(&fail as *const _ as *const _));
        let started = StartServiceW(svc, None);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        started.context("StartService")
    }
}

/// So that opening Reach can start the service without asking for an administrator.
fn allow_starting(svc: SC_HANDLE) -> Result<()> {
    unsafe {
        let sddl = Wide::new(RIGHTS);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.ptr(), SDDL_REVISION_1, &mut sd, None)?;
        let set = SetServiceObjectSecurity(svc, DACL_SECURITY_INFORMATION, sd);
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        set.context("SetServiceObjectSecurity")
    }
}

pub fn stop() -> Result<()> {
    with_service(SERVICE_STOP | SERVICE_QUERY_STATUS, |svc| unsafe {
        let mut st = SERVICE_STATUS::default();
        let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
        for _ in 0..40 {
            QueryServiceStatus(svc, &mut st)?;
            if st.dwCurrentState == SERVICE_STOPPED {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        bail!("the Reach service does not stop")
    })
}

/// Runs `f` on our service; a service that is not installed is fine.
fn with_service(access: u32, f: impl FnOnce(SC_HANDLE) -> Result<()>) -> Result<()> {
    unsafe {
        let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
        let name = Wide::new(SERVICE);
        let out = match OpenServiceW(scm, name.ptr(), access) {
            Ok(svc) => {
                let r = f(svc);
                let _ = CloseServiceHandle(svc);
                r
            }
            Err(e) if e.code() == windows::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(()),
            Err(e) => Err(e).context("OpenService"),
        };
        let _ = CloseServiceHandle(scm);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_may_start_reach_but_not_change_what_runs() {
        unsafe {
            let sddl = Wide::new(RIGHTS);
            let mut sd = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.ptr(), SDDL_REVISION_1, &mut sd, None).unwrap();
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
        let people = RIGHTS.split('(').find(|a| a.contains(";;;IU)")).unwrap();
        let rights: Vec<&str> = people.split(';').nth(2).unwrap().as_bytes().chunks(2).map(|c| std::str::from_utf8(c).unwrap()).collect();
        assert!(rights.contains(&"RP") && rights.contains(&"WP"));
        // Change the program, delete, change rights, take over.
        assert!(!["DC", "SD", "WD", "WO"].iter().any(|r| rights.contains(r)));
    }
}
