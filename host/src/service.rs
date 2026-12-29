//! The LocalSystem service. It only keeps one agent alive in whichever session
//! owns the physical screen, including the sign-in screen after boot.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use windows::core::PWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::*;

use crate::util::{log, Wide};

pub const LOG: &str = "service.log";
static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicIsize = AtomicIsize::new(0);

pub fn run() -> Result<()> {
    let mut name = Wide::new("");
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut().as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()).context("not started by Windows") }
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let name = Wide::new("");
    let Ok(h) = RegisterServiceCtrlHandlerExW(name.ptr(), Some(on_control), None) else {
        return;
    };
    STATUS.store(h.0 as isize, Ordering::SeqCst);
    report(SERVICE_RUNNING);
    log(LOG, "service started");
    if let Err(e) = supervise() {
        log(LOG, &format!("service failed: {e:#}"));
    }
    log(LOG, "service stopped");
    report(SERVICE_STOPPED);
}

unsafe extern "system" fn on_control(
    code: u32,
    _: u32,
    _: *mut c_void,
    _: *mut c_void,
) -> u32 {
    if code == SERVICE_CONTROL_STOP || code == SERVICE_CONTROL_SHUTDOWN {
        STOP.store(true, Ordering::SeqCst);
        report(SERVICE_STOP_PENDING);
    }
    0
}

unsafe fn report(state: SERVICE_STATUS_CURRENT_STATE) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWaitHint: if state == SERVICE_STOP_PENDING { 5000 } else { 0 },
        ..Default::default()
    };
    let h = SERVICE_STATUS_HANDLE(STATUS.load(Ordering::SeqCst) as *mut c_void);
    let _ = SetServiceStatus(h, &status);
}

struct Agent {
    process: HANDLE,
    session: u32,
}

impl Agent {
    unsafe fn alive(&self) -> bool {
        WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT
    }
    unsafe fn kill(self) {
        let _ = TerminateProcess(self.process, 0);
        let _ = CloseHandle(self.process);
    }
}

unsafe fn supervise() -> Result<()> {
    // The agent dies with the service, even if the service crashes.
    let job = CreateJobObjectW(None, None)?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    SetInformationJobObject(
        job,
        JobObjectExtendedLimitInformation,
        &limits as *const _ as *const c_void,
        size_of_val(&limits) as u32,
    )?;

    let mut agent: Option<Agent> = None;
    while !STOP.load(Ordering::SeqCst) {
        let session = WTSGetActiveConsoleSessionId();
        if let Some(a) = agent.take() {
            if a.session == session && a.alive() {
                agent = Some(a);
            } else {
                log(LOG, &format!("agent for session {} is gone", a.session));
                a.kill();
            }
        }
        // 0xFFFFFFFF: Windows is switching sessions, try again shortly.
        if agent.is_none() && session != u32::MAX {
            match launch(session, job) {
                Ok(process) => {
                    log(LOG, &format!("agent started in session {session}"));
                    agent = Some(Agent { process, session });
                }
                Err(e) => {
                    log(LOG, &format!("agent start failed: {e:#}"));
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if let Some(a) = agent {
        a.kill();
    }
    Ok(())
}

/// Starts `reach-host agent` as SYSTEM inside the given session.
unsafe fn launch(session: u32, job: HANDLE) -> Result<HANDLE> {
    let mut own = HANDLE::default();
    OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)?;
    let mut token = HANDLE::default();
    let dup = DuplicateTokenEx(
        own,
        TOKEN_ALL_ACCESS,
        None,
        SecurityImpersonation,
        TokenPrimary,
        &mut token,
    );
    let _ = CloseHandle(own);
    dup.context("DuplicateTokenEx")?;

    let result = (|| {
        SetTokenInformation(token, TokenSessionId, &session as *const _ as *const c_void, 4)
            .context("TokenSessionId")?;
        let exe = std::env::current_exe()?;
        let mut cmd = Wide::new(&format!("\"{}\" agent", exe.display()));
        let mut desktop = Wide::new("winsta0\\default");
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut().as_mut_ptr()),
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        CreateProcessAsUserW(
            Some(token),
            None,
            Some(PWSTR(cmd.as_mut().as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW | CREATE_SUSPENDED,
            None,
            None,
            &si,
            &mut pi,
        )
        .context("CreateProcessAsUser")?;
        let assigned = AssignProcessToJobObject(job, pi.hProcess);
        ResumeThread(pi.hThread);
        let _ = CloseHandle(pi.hThread);
        if let Err(e) = assigned {
            log(LOG, &format!("agent is outside the job: {e}"));
        }
        Ok(pi.hProcess)
    })();
    let _ = CloseHandle(token);
    result
}
