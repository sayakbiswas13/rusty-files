//! `bolt-service`: the small elevated, read-only index service.
//!
//! It reads the NTFS MFT and USN journal of local fixed volumes (which needs administrator rights) and serves
//! index entries and changes to the unelevated app over the named pipe `\\.\pipe\bolt-index-v1`, filtered per
//! caller. All parsing and index logic lives in `bolt-index`; the security model and its limits are documented
//! in [`server`].
//!
//! Run modes:
//! * no arguments: started by the Windows service control manager (service name `BoltIndex`);
//! * `--console`: run the same server in the foreground for debugging (needs an elevated prompt to be useful;
//!   stop it with Ctrl+C).
//!
//! This binary never installs, registers or starts a service itself and never asks for elevation.

mod server;

use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, OnceLock};

use bolt_index::proto::PIPE_NAME;
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::core::{PCWSTR, PWSTR};

const SERVICE_NAME: &str = "BoltIndex";
const NO_ERROR: u32 = 0;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
const ERROR_FAILED_SERVICE_CONTROLLER_CONNECT: u32 = 1063;

static SHARED: OnceLock<Arc<server::Shared>> = OnceLock::new();
/// The `SERVICE_STATUS_HANDLE` from `RegisterServiceCtrlHandlerExW` (null until registered).
static STATUS_HANDLE: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(core::ptr::null_mut());

fn shared() -> &'static Arc<server::Shared> {
    SHARED.get_or_init(server::Shared::new)
}

fn service_name_wide() -> Vec<u16> {
    SERVICE_NAME.encode_utf16().chain(Some(0)).collect()
}

fn report_status(state: SERVICE_STATUS_CURRENT_STATE, exit_code: u32) {
    let handle = STATUS_HANDLE.load(Ordering::SeqCst);
    if handle.is_null() {
        return;
    }
    let accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let pending = state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: u32::from(pending),
        dwWaitHint: if pending { 5000 } else { 0 },
    };
    // SAFETY: `handle` came from RegisterServiceCtrlHandlerExW and stays valid for the life of the process;
    // `status` is a fully initialised struct that lives across the call.
    unsafe {
        let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(handle), &raw const status);
    }
}

/// Control handler: the service control manager calls this on its own thread.
extern "system" fn control_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report_status(SERVICE_STOP_PENDING, NO_ERROR);
            shared().request_stop(PIPE_NAME);
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// Service entry point, called by the dispatcher on a new thread.
extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name = service_name_wide();
    // SAFETY: `name` is NUL-terminated and outlives the call; the handler is a valid `extern "system"` function
    // for the whole life of the process; no context pointer is used.
    let Ok(handle) = (unsafe { RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(control_handler), None) })
    else {
        return;
    };
    STATUS_HANDLE.store(handle.0, Ordering::SeqCst);
    report_status(SERVICE_START_PENDING, NO_ERROR);
    report_status(SERVICE_RUNNING, NO_ERROR);
    let exit_code = match server::run(PIPE_NAME, server::PIPE_SDDL, shared()) {
        Ok(()) => NO_ERROR,
        Err(e) => (e.code().0 as u32) & 0xFFFF,
    };
    report_status(SERVICE_STOPPED, exit_code);
}

fn run_as_service() -> windows::core::Result<()> {
    let mut name = service_name_wide();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: `table` is terminated by a null entry and, like `name`, outlives the call, which only returns once
    // the service has stopped.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
}

fn usage() {
    eprintln!("bolt-service: read-only index service for Bolt");
    eprintln!("  (no arguments)  run under the Windows service control manager as '{SERVICE_NAME}'");
    eprintln!("  --console       run in the foreground for debugging (elevated prompt; Ctrl+C to stop)");
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--console"] => {
            eprintln!("bolt-service: serving {PIPE_NAME} (Ctrl+C to stop)");
            match server::run(PIPE_NAME, server::PIPE_SDDL, shared()) {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("bolt-service: could not serve the pipe: {e}");
                    std::process::ExitCode::FAILURE
                }
            }
        }
        [] => match run_as_service() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                if (e.code().0 as u32) & 0xFFFF == ERROR_FAILED_SERVICE_CONTROLLER_CONNECT {
                    eprintln!("bolt-service: not started by the service control manager.");
                    usage();
                } else {
                    eprintln!("bolt-service: service dispatcher failed: {e}");
                }
                std::process::ExitCode::FAILURE
            }
        },
        _ => {
            usage();
            std::process::ExitCode::FAILURE
        }
    }
}
