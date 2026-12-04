//! Headless desktop backend for `model-router`.
//!
//! Owns multi-project state, login-shell environment resolution (ported from
//! `t3code`), coalesced/backpressured PTY streaming over
//! `model_router::process::StreamAttachment`, typed DTOs, and an optional
//! loopback HTTP+SSE+WebSocket server for browser development and offline QA.

pub mod dev_server;
pub mod dto;
pub mod pty_bridge;
pub mod service;
pub mod shell_env;

pub use dto::*;
pub use pty_bridge::{TerminalFrame, TerminalPump, slice_terminal_history_tail};
pub use service::DesktopService;
pub use shell_env::{ShellEnvResolver, ShellEnvStatus};

/// Reads `name`, then overwrites its value in the environment block and
/// unsets it. `remove_var` alone only unlinks the entry: `/proc/<pid>/environ`
/// (and `ps eww` on macOS) keep serving the bytes the process started with.
///
/// # Safety
///
/// Call from `main` before any other thread starts.
#[cfg(unix)]
pub unsafe fn take_env_secret(name: &str) -> Option<String> {
    unsafe extern "C" {
        static mut environ: *mut *mut libc::c_char;
    }
    let value = std::env::var(name).ok();
    // SAFETY: no other thread reads or writes the environment; every entry
    // is a NUL-terminated `NAME=VALUE` string, and only its value bytes are
    // overwritten.
    unsafe {
        let mut entry = environ;
        while !entry.is_null() && !(*entry).is_null() {
            let bytes = std::ffi::CStr::from_ptr(*entry).to_bytes();
            if bytes.len() > name.len()
                && bytes.starts_with(name.as_bytes())
                && bytes[name.len()] == b'='
            {
                let start = (*entry).add(name.len() + 1);
                std::ptr::write_bytes(start, b'x', bytes.len() - name.len() - 1);
            }
            entry = entry.add(1);
        }
        std::env::remove_var(name);
    }
    value
}

/// Serializes tests that set or read the process environment (including
/// through `DesktopService::new`).
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Applies the login-shell environment (with the usual provider key names)
/// to this process; see [`shell_env::init_process_env`].
///
/// # Safety
///
/// Call from `main`, after [`maybe_run_internal_helper`], before any other
/// thread starts.
pub unsafe fn init_process_env() -> ShellEnvStatus {
    unsafe { shell_env::init_process_env(&service::default_provider_env_keys()) }
}

/// Handles internal re-exec helper modes (`__pty-host` and `__mcp-bridge`)
/// spawned via `std::env::current_exe()` by `model-router`. Must be called as
/// the first line of `main()` in any desktop binary linking `model-router`.
pub fn maybe_run_internal_helper() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == model_router::process::host::ARG)
    {
        model_router::process::host::main();
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == model_router::delegation::broker::BRIDGE_ARG)
    {
        std::process::exit(model_router::delegation::bridge::run());
    }
}
