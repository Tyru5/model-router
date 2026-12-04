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
    // The router's own credentials leave the environment block first, so
    // neither the login-shell probe nor anything else this process starts
    // inherits or reads them (see `model_router::process::env_secret`).
    unsafe {
        model_router::process::capture_env_secrets();
        shell_env::init_process_env(&service::default_provider_env_keys())
    }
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
