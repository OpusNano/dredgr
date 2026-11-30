//! dredgr as a Windows service (V13-b3, D-444): `dredgr service [flags]`, started by the service
//! control manager (`sc.exe create dredgr binPath= "...\dredgr.exe service --data-dir ..."`,
//! install.md). Our own few calls (`StartServiceCtrlDispatcherW`, `RegisterServiceCtrlHandlerExW`,
//! `SetServiceStatus`) rather than a crate: three functions and one struct.
//!
//! The main thread hands itself to the service manager; the service's thread serves (`main.rs`'s
//! `run`, given to [`dispatch`]). dredgr reports running once it listens ([`running`]); a stop,
//! the system's pre-shutdown or shutdown is reported pending and ends dredgr as Ctrl-C does
//! ([`STOP`], in the stop task's `select!`): what is pending saved, the store closed, then
//! [`stopped`] and the exit, status 0. A start that fails (the port taken, a store that does
//! not open) is reported stopped with a service-specific exit code, which the service manager
//! shows (`sc.exe query`) and its recovery actions can act on; the reason is in the log file.
//! Outside a service every function here does nothing.

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, ERROR_FAILED_SERVICE_CONTROLLER_CONNECT, ERROR_SERVICE_SPECIFIC_ERROR, NO_ERROR};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_PRESHUTDOWN, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_PRESHUTDOWN, SERVICE_CONTROL_SHUTDOWN,
    SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
    StartServiceCtrlDispatcherW,
};

/// A stop the service manager asked for: the stop task ends dredgr as on Ctrl-C.
pub static STOP: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The service's name. A service of its own process is told apart by none (the manager does not
/// check it, so `sc.exe create` may name it otherwise); Wine looks it up.
const NAME: &str = "dredgr";

/// How long the manager is told a start or a stop may take before it counts as hung.
const WAIT_HINT_MS: u32 = 30_000;

/// The status handle (a pointer, kept as an address) and the pending step's checkpoint.
static STATUS: Mutex<Option<(usize, u32)>> = Mutex::new(None);

/// What the service's thread runs: serve until stopped; its value is the exit code.
type Run = Box<dyn FnOnce() -> i32 + Send>;
static RUN: Mutex<Option<Run>> = Mutex::new(None);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Hand this thread to the service manager, which runs `run` on the service's own thread; back
/// when the service has stopped other than through the stop task's exit (a start that failed),
/// with `run`'s exit code. Started other than by the manager (from a console): an error saying so.
pub fn dispatch(run: impl FnOnce() -> i32 + Send + 'static) -> Result<i32, String> {
    *RUN.lock().expect("service lock") = Some(Box::new(run));
    // A service has no console: a panic's message goes to the log file too.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crate::log!(Error, "{info}");
        default(info);
    }));
    let mut name = wide(NAME);
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) }, SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None }];
    // SAFETY: the table ends with the null entry the call needs; `name` outlives the call, which
    // returns only once the service has stopped.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        let e = std::io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT as i32) {
            "`dredgr service` is for the service manager to start (sc.exe start dredgr); in a console run dredgr without `service`".into()
        } else {
            format!("the service manager: {e}")
        });
    }
    Ok(EXIT.load(std::sync::atomic::Ordering::Relaxed))
}

static EXIT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The service's thread: registered for controls, reported starting, then `run`.
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut windows_sys::core::PWSTR) {
    let name = wide(NAME);
    // SAFETY: `name` is NUL-terminated and outlives the call; the handler is a plain function.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), std::ptr::null()) };
    if handle.is_null() {
        crate::log!(Error, "the service manager: registering for its controls: {}", std::io::Error::last_os_error());
        EXIT.store(1, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    *STATUS.lock().expect("service lock") = Some((handle as usize, 0));
    report(SERVICE_START_PENDING, 0);
    let code = RUN.lock().expect("service lock").take().map_or(1, |run| run());
    EXIT.store(code, std::sync::atomic::Ordering::Relaxed);
    stopped(code);
}

/// A control from the service manager, on the dispatcher's thread.
unsafe extern "system" fn control(control: u32, _event: u32, _data: *mut core::ffi::c_void, _context: *mut core::ffi::c_void) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_PRESHUTDOWN | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 0);
            STOP.notify_one();
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// dredgr listens: the service is running and takes stops.
pub fn running() {
    report(SERVICE_RUNNING, 0);
}

/// What was pending is saved and the store closed (code 0), or the start failed: the service
/// has stopped. The process ends right after.
pub fn stopped(code: i32) {
    report(SERVICE_STOPPED, code);
}

fn report(state: u32, code: i32) {
    let mut status = STATUS.lock().expect("service lock");
    let Some((handle, checkpoint)) = status.as_mut() else { return };
    let pending = matches!(state, SERVICE_START_PENDING | SERVICE_STOP_PENDING);
    *checkpoint = if pending { *checkpoint + 1 } else { 0 };
    let s = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_PRESHUTDOWN } else { 0 },
        dwWin32ExitCode: if code == 0 { NO_ERROR } else { ERROR_SERVICE_SPECIFIC_ERROR },
        dwServiceSpecificExitCode: code as u32,
        dwCheckPoint: *checkpoint,
        dwWaitHint: if pending { WAIT_HINT_MS } else { 0 },
    };
    // SAFETY: the handle is the one registration gave, valid for the process's life.
    if unsafe { SetServiceStatus(*handle as _, &s) } == 0 {
        crate::log!(Warn, "the service manager: reporting the state {state}: {}", std::io::Error::last_os_error());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service manager's stop, the system's pre-shutdown and shutdown each end dredgr as
    /// Ctrl-C does (Wine sends services no shutdown, so this is where those two are shown);
    /// others are refused, an interrogation answered. Outside a service no status is reported.
    #[test]
    fn stop_preshutdown_and_shutdown_end_dredgr() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        for c in [SERVICE_CONTROL_STOP, SERVICE_CONTROL_PRESHUTDOWN, SERVICE_CONTROL_SHUTDOWN] {
            // SAFETY: the handler reads none of its pointers.
            assert_eq!(unsafe { control(c, 0, std::ptr::null_mut(), std::ptr::null_mut()) }, NO_ERROR, "control {c}");
            rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(5), STOP.notified()).await }).unwrap_or_else(|_| panic!("control {c}: no stop"));
        }
        const PAUSE: u32 = 2;
        // SAFETY: as above.
        assert_eq!(unsafe { control(PAUSE, 0, std::ptr::null_mut(), std::ptr::null_mut()) }, ERROR_CALL_NOT_IMPLEMENTED);
        // SAFETY: as above.
        assert_eq!(unsafe { control(SERVICE_CONTROL_INTERROGATE, 0, std::ptr::null_mut(), std::ptr::null_mut()) }, NO_ERROR);
        assert!(STATUS.lock().expect("lock").is_none());
    }
}
