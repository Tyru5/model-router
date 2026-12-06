//! Thin Tauri v2 shell over `desktop-core`.
//!
//! Exposes typed Tauri commands and `Channel` streams for live run events and
//! Ghostty WASM interactive PTY frames, routes `model-router` notifications
//! through `tauri-plugin-notification`, manages Dock/taskbar attention badges
//! (cleared on window focus), and handles graceful shutdown with interactive
//! `__pty-host` release.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use desktop_core::{DesktopService, RunStreamFrame, ShellEnvStatus, TerminalFrame, dto::*};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent, ipc::Channel};
use tauri_plugin_notification::NotificationExt;

mod updater;

struct AppState {
    service: Arc<DesktopService>,
}

type CmdResult<T> = std::result::Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// Runs `f` on the blocking pool. The body of a sync `async` command runs on
/// a runtime worker, so a few slow ones (hooks, pushes, shell probes,
/// shutdown) would stall every other command.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_recent_projects(state: State<'_, AppState>) -> CmdResult<Vec<ProjectInfo>> {
    let service = Arc::clone(&state.service);
    blocking(move || Ok(service.list_recent_projects())).await
}

#[tauri::command]
async fn open_project(
    state: State<'_, AppState>,
    project: String,
) -> CmdResult<ProjectSettingsDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.open_project(&project).map_err(err)).await
}

#[tauri::command]
async fn repo_info(state: State<'_, AppState>, project: String) -> CmdResult<Option<RepoInfoDto>> {
    let service = Arc::clone(&state.service);
    blocking(move || service.repo_info(&project).map_err(err)).await
}

#[tauri::command(async)]
fn trust_review(state: State<'_, AppState>, project: String) -> CmdResult<Option<TrustReviewDto>> {
    state.service.trust_review(&project).map_err(err)
}

#[tauri::command]
async fn trust_approve(
    state: State<'_, AppState>,
    project: String,
    digest: String,
) -> CmdResult<ProjectSettingsDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.trust_approve(&project, &digest).map_err(err)).await
}

#[tauri::command]
async fn trust_revoke(
    state: State<'_, AppState>,
    project: String,
) -> CmdResult<ProjectSettingsDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.trust_revoke(&project).map_err(err)).await
}

#[tauri::command]
async fn save_workflow(
    state: State<'_, AppState>,
    req: SaveWorkflowRequest,
) -> CmdResult<ProjectSettingsDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.save_workflow(req).map_err(err)).await
}

#[tauri::command]
async fn preview_run(
    state: State<'_, AppState>,
    project: String,
    workflow: String,
    task: String,
) -> CmdResult<PreviewDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.preview_run(&project, &workflow, &task).map_err(err)).await
}

#[tauri::command]
async fn list_runs(state: State<'_, AppState>, project: String) -> CmdResult<Vec<RunListItem>> {
    let service = Arc::clone(&state.service);
    blocking(move || service.list_runs(&project).map_err(err)).await
}

#[tauri::command(async)]
fn get_run(state: State<'_, AppState>, project: String, run_id: String) -> CmdResult<RunDetailDto> {
    state.service.get_run(&project, &run_id).map_err(err)
}

#[tauri::command]
async fn start_run(state: State<'_, AppState>, req: StartRunRequest) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.start_run(req).map_err(err)).await
}

#[tauri::command]
async fn adopt_detached(
    state: State<'_, AppState>,
    project: String,
    cols: u16,
    rows: u16,
) -> CmdResult<Vec<String>> {
    let service = Arc::clone(&state.service);
    blocking(move || service.adopt_detached(&project, cols, rows).map_err(err)).await
}

#[tauri::command(async)]
fn cancel_run(state: State<'_, AppState>, run_id: String) -> CmdResult<bool> {
    state.service.cancel_run(&run_id).map_err(err)
}

#[tauri::command]
async fn confirm_stage(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.confirm_stage(&project, &run_id).map_err(err)).await
}

#[tauri::command]
async fn retry_stage(
    state: State<'_, AppState>,
    req: RetryStageRequest,
) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.retry_stage(req).map_err(err)).await
}

#[tauri::command]
async fn retry_candidate(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
    stage_id: String,
    candidate_id: String,
) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || {
        service
            .retry_candidate(&project, &run_id, &stage_id, &candidate_id)
            .map_err(err)
    })
    .await
}

#[tauri::command]
async fn take_over(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.take_over(&project, &run_id).map_err(err)).await
}

#[tauri::command]
async fn allow_repair(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.allow_repair(&project, &run_id).map_err(err)).await
}

#[tauri::command]
async fn edit_handoff(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
    summary: String,
) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || {
        service
            .edit_handoff(&project, &run_id, summary)
            .map_err(err)
    })
    .await
}

#[tauri::command]
async fn fork_run(state: State<'_, AppState>, req: ForkRunRequest) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.fork_run(req).map_err(err)).await
}

#[tauri::command]
async fn get_run_diff(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
    stage_id: Option<String>,
) -> CmdResult<RunDiffDto> {
    let service = Arc::clone(&state.service);
    blocking(move || {
        service
            .get_run_diff(&project, &run_id, stage_id.as_deref())
            .map_err(err)
    })
    .await
}

#[tauri::command]
async fn get_run_activity(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
) -> CmdResult<RunActivityDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.run_activity(&project, &run_id).map_err(err)).await
}

#[tauri::command(async)]
fn get_handoffs(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
) -> CmdResult<Vec<StageHandoffDto>> {
    state.service.get_handoffs(&project, &run_id).map_err(err)
}

#[tauri::command]
async fn apply_worktree_plan(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
) -> CmdResult<ApplyPlanDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.apply_worktree_plan(&project, &run_id).map_err(err)).await
}

#[tauri::command]
async fn apply_worktree(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
    check_only: bool,
    approved_digest: String,
) -> CmdResult<ApplyResultDto> {
    let service = Arc::clone(&state.service);
    blocking(move || {
        service
            .apply_worktree(&project, &run_id, check_only, &approved_digest)
            .map_err(err)
    })
    .await
}

#[tauri::command]
async fn ship_plan(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
) -> CmdResult<ShipPlanDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.ship_plan(&project, &run_id).map_err(err)).await
}

#[tauri::command]
async fn ship_confirm_stage(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
    approved_digest: String,
) -> CmdResult<RunDetailDto> {
    let service = Arc::clone(&state.service);
    blocking(move || {
        service
            .ship_confirm_stage(&project, &run_id, &approved_digest)
            .map_err(err)
    })
    .await
}

#[tauri::command]
async fn ship_apply(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
    approved_digest: String,
    on_log: Channel<String>,
) -> CmdResult<model_router::ship::Outcome> {
    let service = Arc::clone(&state.service);
    blocking(move || {
        service
            .ship_apply(&project, &run_id, &approved_digest, |line| {
                let _ = on_log.send(line);
            })
            .map_err(err)
    })
    .await
}

#[tauri::command(async)]
fn subscribe_events(state: State<'_, AppState>, channel: Channel<RunStreamFrame>) {
    let rx = state.service.subscribe_events();
    std::thread::Builder::new()
        .name("mr-tauri-events".into())
        .spawn(move || {
            while let Ok(frame) = rx.recv() {
                if channel.send(frame).is_err() {
                    break;
                }
            }
        })
        .ok();
}

#[tauri::command]
async fn pty_attach(
    state: State<'_, AppState>,
    project: String,
    run_id: String,
    cols: u16,
    rows: u16,
    channel: Channel<TerminalFrame>,
) -> CmdResult<u64> {
    let service = Arc::clone(&state.service);
    blocking(move || {
        service
            .pty_attach(&project, &run_id, cols, rows, true, move |frame| {
                channel.send(frame).is_ok()
            })
            .map_err(err)
    })
    .await
}

// Input may wait for the harness to read a large paste, so it runs on the
// blocking pool; the frontend sends one write at a time to keep the order.
// Acks and resizes stay synchronous and quick.
#[tauri::command]
async fn pty_write(
    state: State<'_, AppState>,
    run_id: String,
    attach_id: u64,
    data_b64: String,
) -> CmdResult<usize> {
    let bytes = BASE64
        .decode(data_b64)
        .map_err(|e| format!("Invalid base64 input: {e}"))?;
    let service = Arc::clone(&state.service);
    blocking(move || service.pty_write(&run_id, attach_id, &bytes).map_err(err)).await
}

#[tauri::command]
fn pty_ack(state: State<'_, AppState>, run_id: String, attach_id: u64, seq: u64) {
    state.service.pty_ack(&run_id, attach_id, seq);
}

#[tauri::command]
fn pty_resize(
    state: State<'_, AppState>,
    run_id: String,
    attach_id: u64,
    cols: u16,
    rows: u16,
) -> CmdResult<bool> {
    state
        .service
        .pty_resize(&run_id, attach_id, cols, rows)
        .map_err(err)
}

#[tauri::command]
async fn pty_detach(
    state: State<'_, AppState>,
    run_id: String,
    attach_id: u64,
    release_host: bool,
) -> CmdResult<bool> {
    let service = Arc::clone(&state.service);
    blocking(move || Ok(service.pty_detach(&run_id, attach_id, release_host))).await
}

#[tauri::command]
fn pty_finish_with_handoff(state: State<'_, AppState>, run_id: String) -> bool {
    state.service.pty_finish_with_handoff(&run_id)
}

#[tauri::command]
async fn doctor(state: State<'_, AppState>, project: String) -> CmdResult<DoctorBundleDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.doctor(&project).map_err(err)).await
}

#[tauri::command]
async fn refresh_catalog(
    state: State<'_, AppState>,
    project: String,
    harness: String,
) -> CmdResult<CatalogDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.refresh_catalog(&project, &harness).map_err(err)).await
}

#[tauri::command]
async fn get_stats(
    state: State<'_, AppState>,
    project: String,
    all_projects: bool,
) -> CmdResult<StatsDto> {
    let service = Arc::clone(&state.service);
    blocking(move || service.get_stats(&project, all_projects).map_err(err)).await
}

#[tauri::command(async)]
fn list_schedules(state: State<'_, AppState>, project: String) -> CmdResult<Vec<ScheduleDto>> {
    state.service.list_schedules(&project).map_err(err)
}

#[tauri::command(async)]
fn approve_schedule(
    state: State<'_, AppState>,
    project: String,
    schedule_id: String,
    digest: String,
) -> CmdResult<ScheduleDto> {
    state
        .service
        .approve_schedule(&project, &schedule_id, &digest)
        .map_err(err)
}

#[tauri::command(async)]
fn shell_env_status(state: State<'_, AppState>) -> ShellEnvStatus {
    state.service.shell_env_status()
}

#[tauri::command]
async fn refresh_shell_env(state: State<'_, AppState>) -> CmdResult<ShellEnvStatus> {
    let service = Arc::clone(&state.service);
    blocking(move || service.refresh_shell_env().map_err(err)).await
}

#[tauri::command(async)]
fn quit_status(state: State<'_, AppState>) -> QuitStatusDto {
    state.service.quit_status()
}

#[tauri::command]
async fn confirm_shutdown(
    app: AppHandle,
    state: State<'_, AppState>,
    leave_interactive_running: bool,
) -> CmdResult<Vec<String>> {
    let service = Arc::clone(&state.service);
    let released = blocking(move || Ok(service.shutdown(leave_interactive_running))).await?;
    app.exit(0);
    Ok(released)
}

/// Opens an http(s) link in the default browser; the webview drops
/// `window.open`. Argument vector only, no shell.
#[tauri::command]
fn open_external_url(url: String) -> CmdResult<()> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Only http and https links open outside the app".into());
    }
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(target_os = "macos"))]
    let opener = "xdg-open";
    std::process::Command::new(opener)
        .arg(&url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut child| {
            // Reap it, or it lingers as a zombie until the app exits.
            std::thread::spawn(move || child.wait());
        })
        .map_err(|e| format!("Open {url}: {e}"))
}

#[tauri::command]
fn update_status(app: AppHandle) -> updater::UpdateStatus {
    updater::status(&app)
}

/// A manual check: reports "up to date" too. Progress arrives as events.
#[tauri::command]
fn check_for_updates(app: AppHandle) {
    tauri::async_runtime::spawn(async move { updater::check(&app, true).await });
}

/// Restarts into the installed update, stopping runs as quitting does.
#[tauri::command]
async fn restart_to_update(
    app: AppHandle,
    state: State<'_, AppState>,
    leave_interactive_running: bool,
) -> CmdResult<()> {
    let service = Arc::clone(&state.service);
    blocking(move || Ok(service.shutdown(leave_interactive_running))).await?;
    app.restart();
}

#[tauri::command(async)]
fn set_badge_count(app: AppHandle, count: Option<i64>) -> CmdResult<()> {
    if let Some(window) = app.get_webview_window("main") {
        window.set_badge_count(count).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The default macOS menu plus Check for Updates…, Settings… (Cmd+,), Show
/// All, and View > Toggle Sidebar (Cmd+B); the frontend acts on the `menu` event.
/// macOS's own Quit (Cmd+Q, the app menu) terminates without asking. Swap
/// it for an item that asks first while runs or terminals are live, as
/// closing the window does.
#[cfg(target_os = "macos")]
fn with_app_menu(
    builder: tauri::Builder<tauri::Wry>,
    svc: Arc<DesktopService>,
) -> tauri::Builder<tauri::Wry> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    const QUIT: &str = "mr-quit";
    const UPDATES: &str = "mr-check-updates";
    const SETTINGS: &str = "mr-settings";
    const SIDEBAR: &str = "mr-toggle-sidebar";
    builder
        .menu(|app| {
            let menu = Menu::default(app)?;
            let items = menu.items()?;
            // The default menu's first submenu is the app menu: About first, Quit last.
            if let Some(app_menu) = items.first().and_then(|item| item.as_submenu()) {
                app_menu.insert_items(
                    &[
                        &MenuItem::with_id(app, UPDATES, "Check for Updates…", true, None::<&str>)?,
                        &PredefinedMenuItem::separator(app)?,
                        &MenuItem::with_id(app, SETTINGS, "Settings…", true, Some("CmdOrCtrl+,"))?,
                    ],
                    1,
                )?;
                let entries = app_menu.items()?;
                if entries
                    .last()
                    .is_some_and(|entry| entry.as_predefined_menuitem().is_some())
                {
                    app_menu.remove_at(entries.len() - 1)?;
                    // Tauri's default omits Show All; it goes after Hide Others,
                    // before the separator above Quit.
                    app_menu
                        .insert(&PredefinedMenuItem::show_all(app, None)?, entries.len() - 2)?;
                    let label = format!("Quit {}", app.package_info().name);
                    app_menu.append(&MenuItem::with_id(
                        app,
                        QUIT,
                        label,
                        true,
                        Some("CmdOrCtrl+Q"),
                    )?)?;
                }
            }
            if let Some(view) = items
                .iter()
                .filter_map(|item| item.as_submenu())
                .find(|sub| sub.text().is_ok_and(|t| t == "View"))
            {
                view.insert_items(
                    &[
                        &MenuItem::with_id(
                            app,
                            SIDEBAR,
                            "Toggle Sidebar",
                            true,
                            Some("CmdOrCtrl+B"),
                        )?,
                        &PredefinedMenuItem::separator(app)?,
                    ],
                    0,
                )?;
            }
            Ok(menu)
        })
        .on_menu_event(move |app, event| {
            let action = match event.id().as_ref() {
                SETTINGS => Some("settings"),
                SIDEBAR => Some("toggle-sidebar"),
                UPDATES => {
                    let handle = app.clone();
                    tauri::async_runtime::spawn(async move { updater::check(&handle, true).await });
                    Some("updates")
                }
                _ => None,
            };
            if let Some(action) = action {
                let _ = app.emit("menu", action);
                return;
            }
            if event.id() != QUIT {
                return;
            }
            let status = svc.quit_status();
            let busy = status.active_runs > 0 || status.live_terminals > 0;
            match app.get_webview_window("main") {
                Some(window) if busy => {
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                    let _ = window.emit("quit-requested", ());
                }
                // `RunEvent::Exit` shuts down.
                _ => app.exit(0),
            }
        })
}

#[cfg(not(target_os = "macos"))]
fn with_app_menu(
    builder: tauri::Builder<tauri::Wry>,
    _svc: Arc<DesktopService>,
) -> tauri::Builder<tauri::Wry> {
    builder
}

pub fn run() {
    let service = DesktopService::new(None);
    let svc_for_setup = Arc::clone(&service);
    let svc_for_close = Arc::clone(&service);
    let svc_for_exit = Arc::clone(&service);

    with_app_menu(tauri::Builder::default(), Arc::clone(&service))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState { service })
        .setup(move |app| {
            app.manage(updater::Updates::new(app.handle()));
            updater::start(app.handle());

            // Route core `model-router` desktop notifications through native Tauri notifications.
            let handle = app.handle().clone();
            model_router::notify::set_desktop_sink(Some(Arc::new(move |event| {
                let _ = handle
                    .notification()
                    .builder()
                    .title(&event.title)
                    .body(&event.body)
                    .show();
            })));

            // Sync Dock/taskbar badge count on background attention events (cleared on window focus).
            let badge_handle = app.handle().clone();
            let rx = svc_for_setup.subscribe_events();
            let _ = std::thread::Builder::new()
                .name("mr-badge-sync".into())
                .spawn(move || {
                    while let Ok(frame) = rx.recv() {
                        let count = match frame {
                            RunStreamFrame::State {
                                attention_count, ..
                            }
                            | RunStreamFrame::InteractiveHandoff {
                                attention_count, ..
                            }
                            | RunStreamFrame::Done {
                                attention_count, ..
                            } => Some(attention_count),
                            _ => None,
                        };
                        if let Some(n) = count
                            && let Some(win) = badge_handle.get_webview_window("main")
                            && !win.is_focused().unwrap_or(false)
                        {
                            let badge = (n > 0).then_some(n as i64);
                            let _ = win.set_badge_count(badge);
                        }
                    }
                });
            Ok(())
        })
        .on_window_event(move |window, event| match event {
            WindowEvent::Focused(true) => {
                let _ = window.set_badge_count(None);
            }
            WindowEvent::CloseRequested { api, .. } => {
                // With runs or terminals live, the frontend asks first
                // (QuitModal) and quits through `confirm_shutdown`.
                let status = svc_for_close.quit_status();
                if status.active_runs > 0 || status.live_terminals > 0 {
                    api.prevent_close();
                    let _ = window.emit("quit-requested", ());
                }
            }
            WindowEvent::Destroyed => {
                // Leave interactive hosts running on unexpected window destroy so
                // the user never loses a live interactive harness. A no-op
                // after `confirm_shutdown`.
                svc_for_close.shutdown(true);
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            list_recent_projects,
            open_project,
            repo_info,
            trust_review,
            trust_approve,
            trust_revoke,
            save_workflow,
            preview_run,
            list_runs,
            get_run,
            start_run,
            adopt_detached,
            cancel_run,
            confirm_stage,
            retry_stage,
            retry_candidate,
            take_over,
            allow_repair,
            edit_handoff,
            fork_run,
            get_run_diff,
            get_run_activity,
            get_handoffs,
            apply_worktree_plan,
            apply_worktree,
            ship_plan,
            ship_confirm_stage,
            ship_apply,
            subscribe_events,
            pty_attach,
            pty_write,
            pty_ack,
            pty_resize,
            pty_detach,
            pty_finish_with_handoff,
            doctor,
            refresh_catalog,
            get_stats,
            list_schedules,
            approve_schedule,
            shell_env_status,
            refresh_shell_env,
            quit_status,
            confirm_shutdown,
            set_badge_count,
            open_external_url,
            update_status,
            check_for_updates,
            restart_to_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Model Router desktop")
        .run(move |_app, event| {
            // macOS Dock Quit and logout terminate without closing the window
            // or asking: tauri sends only `Exit`. Shut down here so harnesses
            // stop and a commit or apply in progress finishes; interactive
            // harnesses keep running for `mr`. A no-op after
            // `confirm_shutdown` or `Destroyed`.
            if let RunEvent::Exit = event {
                svc_for_exit.shutdown(true);
            }
        });
}
