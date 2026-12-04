//! Standalone loopback HTTP + SSE + WebSocket server for browser dev mode
//! and offline QA of the `model-router` desktop frontend.

use desktop_core::{DesktopService, dev_server};
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

static SIGNALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::Relaxed);
}

/// Ctrl-C and SIGTERM end the server through `shutdown`, so harnesses stop.
fn install_signal_handlers() {
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: the handler only stores to an atomic.
        unsafe {
            libc::signal(signal, on_signal as *const () as libc::sighandler_t);
        }
    }
}

fn main() -> anyhow::Result<()> {
    desktop_core::maybe_run_internal_helper();
    // Nothing this process starts gets the token, the login-shell probe
    // included (harness launches also drop it), and nothing running as this
    // user reads it from the environment block. SAFETY: first thing in
    // `main`, before any thread starts.
    let token = unsafe { desktop_core::take_env_secret(model_router::adapters::DESKTOP_TOKEN_VAR) }
        .filter(|s| !s.trim().is_empty());
    // SAFETY: still before any thread starts.
    unsafe {
        desktop_core::init_process_env();
    }

    let mut addr: SocketAddr = "127.0.0.1:4789".parse()?;
    let mut project = std::env::current_dir()?;
    let mut config: Option<PathBuf> = None;
    let mut ui_url = "http://127.0.0.1:5173".to_owned();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--addr" => {
                addr = args.next().expect("--addr requires a value").parse()?;
            }
            "--project" | "-C" => {
                project = PathBuf::from(args.next().expect("--project requires a path"));
            }
            "--config" => {
                config = Some(PathBuf::from(
                    args.next().expect("--config requires a path"),
                ));
            }
            // Any local process can read a command line.
            "--token" => anyhow::bail!(
                "--token is not accepted: set {} instead",
                model_router::adapters::DESKTOP_TOKEN_VAR
            ),
            "--ui-url" => {
                ui_url = args.next().expect("--ui-url requires a value");
            }
            other => anyhow::bail!("Unknown argument: {other}"),
        }
    }

    let project = model_router::catalog::check_project(&project)?;
    let _ = model_router::storage::remember_project(&project);
    let service = DesktopService::new(config);
    // Every request needs this; a fresh one per launch unless given.
    let token = token.unwrap_or_else(|| {
        format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        )
    });
    let stop = Arc::new(AtomicBool::new(false));
    let bound = dev_server::serve(
        addr,
        Arc::clone(&service),
        project.display().to_string(),
        token.clone(),
        Arc::clone(&stop),
    )?;
    install_signal_handlers();
    eprintln!(
        "model-router desktop-dev-server listening on http://{bound} (project: {})",
        project.display()
    );
    eprintln!("Open {ui_url}/#token={token}");

    while !stop.load(Ordering::Relaxed) && !SIGNALLED.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
    }
    stop.store(true, Ordering::Relaxed);
    service.shutdown(false);
    Ok(())
}
