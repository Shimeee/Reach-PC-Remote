//! Looking at, starting and stopping the service. Signed-in people may do that;
//! changing whether it starts with Windows needs an administrator.

use windows::core::w;
use windows::Win32::System::Services::*;

pub struct State {
    pub running: bool,
    pub auto: bool,
}

/// None: there is no service on this PC.
pub fn state() -> Option<State> {
    with(SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG, |svc| unsafe {
        let mut now = SERVICE_STATUS::default();
        QueryServiceStatus(svc, &mut now)?;
        // The answer carries its texts behind it; 8 KB is the most Windows sends.
        let mut buf = [0u64; 1024];
        let config = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
        let mut need = 0;
        QueryServiceConfigW(svc, Some(config), size_of_val(&buf) as u32, &mut need)?;
        Ok(State { running: now.dwCurrentState != SERVICE_STOPPED, auto: (*config).dwStartType == SERVICE_AUTO_START })
    })
    .ok()
}

pub fn start() -> windows::core::Result<()> {
    with(SERVICE_START, |svc| unsafe { StartServiceW(svc, None) })
}

pub fn stop() -> windows::core::Result<()> {
    with(SERVICE_STOP, |svc| unsafe { ControlService(svc, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) })
}

fn with<T>(access: u32, f: impl FnOnce(SC_HANDLE) -> windows::core::Result<T>) -> windows::core::Result<T> {
    unsafe {
        let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
        let out = OpenServiceW(scm, w!("Reach"), access).and_then(|svc| {
            let out = f(svc);
            let _ = CloseServiceHandle(svc);
            out
        });
        let _ = CloseServiceHandle(scm);
        out
    }
}
