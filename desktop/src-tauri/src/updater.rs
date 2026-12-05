//! In-app updates from the release feed in `plugins.updater` (tauri.conf.json).
//!
//! Behaves like Agendex and Streamer.Share: checks 10 s after launch and every
//! 4 h, downloads and installs a newer release in the background, then offers
//! a restart. On macOS and Linux `install` replaces the app on disk, so a user
//! who never restarts gets the update on the next launch. Only a manual check
//! reports "up to date" or a failed check; automatic checks stay quiet until
//! there is news, which includes a release that fails to download, verify,
//! or install (`Error::version`).

use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

const FIRST_CHECK: Duration = Duration::from_secs(10);
const INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);
// Without timeouts a stalled request (sleep, network change) would leave the
// phase at Checking or Downloading, blocking every later check until restart.
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
pub const EVENT: &str = "update-status";

#[derive(Clone, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    Unsupported {
        reason: String,
    },
    Idle,
    Checking {
        manual: bool,
    },
    UpToDate {
        manual: bool,
    },
    Downloading {
        version: String,
        percent: Option<u8>,
    },
    Ready {
        version: String,
    },
    Error {
        manual: bool,
        /// The release that failed to download, verify, or install; `None`
        /// when the feed itself couldn't be read.
        version: Option<String>,
        message: String,
    },
}

#[derive(Clone, Serialize)]
pub struct UpdateStatus {
    current_version: String,
    #[serde(flatten)]
    phase: Phase,
}

pub struct Updates {
    phase: Mutex<Phase>,
}

impl Updates {
    pub fn new(app: &AppHandle) -> Self {
        let phase = match unsupported_reason(app) {
            Some(reason) => Phase::Unsupported { reason },
            None => Phase::Idle,
        };
        Self {
            phase: Mutex::new(phase),
        }
    }

    fn phase(&self) -> Phase {
        self.phase.lock().expect("update state").clone()
    }
}

fn unsupported_reason(app: &AppHandle) -> Option<String> {
    if cfg!(debug_assertions) {
        return Some("Development builds don't update themselves.".into());
    }
    // Only the release workflow opts in. Any other build, such as a CI
    // artifact or a local `tauri build`, would otherwise replace itself with
    // the published release.
    if option_env!("MODEL_ROUTER_DESKTOP_UPDATES") != Some("1") {
        return Some("Only published releases update themselves. Download new versions from the releases page.".into());
    }
    let pubkey = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|c| c.get("pubkey"))
        .and_then(|k| k.as_str())
        .unwrap_or_default();
    if pubkey.trim().is_empty() {
        return Some("This build has no update signing key, so it can't verify updates. Download new versions from the releases page.".into());
    }
    None
}

pub fn status(app: &AppHandle) -> UpdateStatus {
    UpdateStatus {
        current_version: app.package_info().version.to_string(),
        phase: app.state::<Updates>().phase(),
    }
}

fn set(app: &AppHandle, phase: Phase) {
    *app.state::<Updates>().phase.lock().expect("update state") = phase;
    let _ = app.emit(EVENT, status(app));
}

/// Starts the launch check and the 4-hour timer.
pub fn start(app: &AppHandle) {
    if matches!(app.state::<Updates>().phase(), Phase::Unsupported { .. }) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            check(&app, false).await;
            tokio::time::sleep(INTERVAL).await;
        }
    });
}

/// Checks the feed and, when a newer release exists, downloads and installs it.
pub async fn check(app: &AppHandle, manual: bool) {
    // One check at a time; a downloaded update waits for the restart.
    {
        let state = app.state::<Updates>();
        let mut phase = state.phase.lock().expect("update state");
        match &*phase {
            Phase::Unsupported { .. }
            | Phase::Checking { .. }
            | Phase::Downloading { .. }
            | Phase::Ready { .. } => return,
            _ => *phase = Phase::Checking { manual },
        }
    }
    let _ = app.emit(EVENT, status(app));

    let update = match app
        .updater_builder()
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())
    {
        Ok(updater) => updater.check().await.map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    let mut update = match update {
        Ok(Some(update)) => update,
        Ok(None) => return set(app, Phase::UpToDate { manual }),
        Err(e) => {
            eprintln!("[model-router-desktop] update check failed: {e}");
            return set(
                app,
                Phase::Error {
                    manual,
                    version: None,
                    message: format!("Couldn't check for updates: {e}"),
                },
            );
        }
    };

    update.timeout = Some(DOWNLOAD_TIMEOUT);
    let version = update.version.clone();
    set(
        app,
        Phase::Downloading {
            version: version.clone(),
            percent: None,
        },
    );
    let mut received = 0u64;
    let mut shown = None;
    let progress_app = app.clone();
    let progress_version = version.clone();
    let bytes = update
        .download(
            move |chunk, total| {
                received += chunk as u64;
                let percent = total
                    .filter(|t| *t > 0)
                    .map(|t| (received.saturating_mul(100) / t).min(100) as u8);
                // One event per whole percent, not per chunk.
                if percent != shown {
                    shown = percent;
                    set(
                        &progress_app,
                        Phase::Downloading {
                            version: progress_version.clone(),
                            percent,
                        },
                    );
                }
            },
            || {},
        )
        .await;
    let result = bytes
        .map_err(|e| e.to_string())
        .and_then(|bytes| update.install(bytes).map_err(|e| e.to_string()));
    match result {
        Ok(()) => set(app, Phase::Ready { version }),
        Err(e) => {
            eprintln!("[model-router-desktop] update {version} failed: {e}");
            set(
                app,
                Phase::Error {
                    manual,
                    message: format!("Couldn't install {version}: {e}"),
                    version: Some(version),
                },
            );
        }
    }
}
