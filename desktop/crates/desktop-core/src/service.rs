//! Core desktop application service wrapping `model_router::session::SessionHub`,
//! `ShellEnvResolver`, and active `TerminalPump` instances.
//!
//! Both the Tauri v2 shell (`src-tauri`) and the loopback HTTP+SSE+WS dev server
//! (`dev_server`) delegate every operation here, ensuring identical safety
//! enforcement (`docs/safety.md`) and testability.

use crate::{
    dto::*,
    pty_bridge::{TerminalFrame, TerminalPump},
    shell_env::{ShellEnvResolver, ShellEnvStatus},
};
use anyhow::{Context, Result, ensure};
use model_router::{
    catalog,
    config::Role,
    config::{self, Settings},
    cost,
    delegation::schedules,
    doctor,
    engine::{self, Action, Cmd, Run, Status},
    fanout, history,
    session::{SessionEvent, SessionHub},
    ship, snapshot, stats, storage, trust,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

/// Maximum unified patch bytes loaded for UI diff views (2 MiB).
const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;
/// A saved ship plan lists paths and a message; far below this.
const MAX_PLAN_BYTES: u64 = 8 * 1024 * 1024;
/// Grace period waiting for cancelled workers on app shutdown.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);
/// How long shutdown waits for a ship or apply that can't be cancelled.
const WRITE_GRACE: Duration = Duration::from_secs(60);
/// How long terminal input waits for a harness that stopped reading.
const INPUT_WAIT: Duration = Duration::from_secs(5);

struct CachedShipPlan {
    plan: ship::Plan,
    dir: PathBuf,
    digest: String,
}

/// Shared desktop backend service.
pub struct DesktopService {
    hub: Arc<SessionHub>,
    shell_env: Arc<ShellEnvResolver>,
    explicit_config: Mutex<Option<PathBuf>>,
    /// The UI attachment of each run's terminal, with its attach id.
    pumps: Mutex<HashMap<String, (u64, Arc<TerminalPump>)>>,
    next_attach: AtomicU64,
    /// Ad-hoc ship previews, by (project, run id).
    ship_plans: Mutex<HashMap<(PathBuf, String), CachedShipPlan>>,
    /// Held for the whole shutdown, so a second caller waits for the first.
    shut_down: Mutex<bool>,
    /// Set when shutdown starts; stops ad-hoc ship hooks before they commit.
    quitting: AtomicBool,
    /// Ad-hoc ships, worktree applies, and run creation writing to a
    /// checkout now. They run outside the hub, and quitting halfway could
    /// leave a commit without its branch or index update, a patch half
    /// applied, or a half-made worktree.
    checkout_writes: (Mutex<usize>, Condvar),
    stream_subscribers: Mutex<Vec<mpsc::SyncSender<RunStreamFrame>>>,
}

impl DesktopService {
    /// Initializes the service, registers `SessionHub` as the process-wide
    /// `engine::RunHost`, and starts the background login-shell env resolver.
    pub fn new(explicit_config: Option<PathBuf>) -> Arc<Self> {
        let hub = SessionHub::new();
        hub.set_default_config(explicit_config.clone());
        engine::set_run_host(hub.as_run_host());
        let shell_env = ShellEnvResolver::new();

        let service = Arc::new(Self {
            hub: Arc::clone(&hub),
            shell_env: Arc::clone(&shell_env),
            explicit_config: Mutex::new(explicit_config),
            pumps: Mutex::new(HashMap::new()),
            next_attach: AtomicU64::new(1),
            ship_plans: Mutex::new(HashMap::new()),
            shut_down: Mutex::new(false),
            quitting: AtomicBool::new(false),
            checkout_writes: (Mutex::new(0), Condvar::new()),
            stream_subscribers: Mutex::new(Vec::new()),
        });

        // Forward SessionHub events to RunStreamFrame subscribers.
        let hub_rx = hub.subscribe();
        let svc = Arc::clone(&service);
        let _ = std::thread::Builder::new()
            .name("mr-desktop-events".into())
            .spawn(move || {
                while let Ok(event) = hub_rx.recv() {
                    let attention = svc.hub.attention_count();
                    let frame = match event {
                        SessionEvent::State { run_id, run } => RunStreamFrame::State {
                            run_id,
                            status: run.status.as_str().to_owned(),
                            attention_count: attention,
                            run,
                        },
                        SessionEvent::Output { run_id, lines } => {
                            RunStreamFrame::Output { run_id, lines }
                        }
                        SessionEvent::InteractiveHandoff { run_id, handoff } => {
                            RunStreamFrame::InteractiveHandoff {
                                run_id,
                                handoff,
                                attention_count: attention,
                            }
                        }
                        SessionEvent::TerminalReady { run_id } => {
                            RunStreamFrame::TerminalReady { run_id }
                        }
                        SessionEvent::Done {
                            run_id, outcome, ..
                        } => RunStreamFrame::Done {
                            run_id,
                            outcome: map_outcome(outcome),
                            attention_count: attention,
                        },
                    };
                    svc.emit_stream_frame(frame);
                }
            });

        service
    }

    /// Subscribes to live [`RunStreamFrame`]s across all projects/runs.
    pub fn subscribe_events(&self) -> mpsc::Receiver<RunStreamFrame> {
        let (tx, rx) = mpsc::sync_channel(1024);
        self.stream_subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(tx);
        rx
    }

    fn emit_stream_frame(&self, frame: RunStreamFrame) {
        let mut subs = self
            .stream_subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        subs.retain(|tx| {
            !matches!(
                tx.try_send(frame.clone()),
                Err(mpsc::TrySendError::Disconnected(_))
            )
        });
    }

    fn explicit_config(&self) -> Option<PathBuf> {
        self.explicit_config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn shell_env_status(&self) -> ShellEnvStatus {
        self.shell_env.status()
    }

    pub fn refresh_shell_env(&self) -> Result<ShellEnvStatus> {
        self.shell_env.refresh_blocking()
    }

    // -------------------------------------------------------------------------
    // Projects & Trust
    // -------------------------------------------------------------------------

    pub fn list_recent_projects(&self) -> Vec<ProjectInfo> {
        let mut out = Vec::new();
        for path in storage::recent_projects() {
            if let Ok(info) = self.inspect_project(&path) {
                out.push(info);
            }
        }
        out
    }

    pub fn open_project(&self, project: &str) -> Result<ProjectSettingsDto> {
        let path = catalog::check_project(Path::new(project))?;
        let _ = storage::remember_project(&path);
        let explicit = self.explicit_config();
        let loaded = config::load_config(&path, explicit.as_deref())?;
        let raw_workflow_count = loaded.settings.workflows.len();
        let info = self.build_project_info(&path, &loaded);
        let safe_settings = loaded.safe();
        Ok(ProjectSettingsDto {
            project: info,
            settings: safe_settings,
            raw_workflow_count,
        })
    }

    pub fn repo_info(&self, project: &str) -> Result<Option<RepoInfoDto>> {
        let path = catalog::check_project(Path::new(project))?;
        Ok(storage::repo_info(&path).map(RepoInfoDto::from))
    }

    pub fn trust_review(&self, project: &str) -> Result<Option<TrustReviewDto>> {
        let path = catalog::check_project(Path::new(project))?;
        let loaded = config::load_config(&path, self.explicit_config().as_deref())?;
        Ok(loaded.review().map(|r| review_to_dto(&loaded, r)))
    }

    /// Trusts the project config the user reviewed: refused when the config
    /// changed since, so an edit made while the dialog was open is never
    /// trusted unseen.
    pub fn trust_approve(&self, project: &str, digest: &str) -> Result<ProjectSettingsDto> {
        let path = catalog::check_project(Path::new(project))?;
        let loaded = config::load_config(&path, self.explicit_config().as_deref())?;
        if let Some(review) = loaded.review() {
            ensure!(
                review.digest == digest,
                "The project config changed after you reviewed it; review it again"
            );
            trust::approve(review)?;
        }
        self.open_project(&path.display().to_string())
    }

    pub fn trust_revoke(&self, project: &str) -> Result<ProjectSettingsDto> {
        let path = catalog::check_project(Path::new(project))?;
        trust::revoke(&path)?;
        self.open_project(&path.display().to_string())
    }

    fn inspect_project(&self, path: &Path) -> Result<ProjectInfo> {
        let path = catalog::check_project(path)?;
        let loaded = config::load_config(&path, self.explicit_config().as_deref())?;
        Ok(self.build_project_info(&path, &loaded))
    }

    fn build_project_info(&self, path: &Path, loaded: &config::Loaded) -> ProjectInfo {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
            .to_owned();
        let trust_review = loaded.review().map(|r| review_to_dto(loaded, r));
        ProjectInfo {
            path: path.display().to_string(),
            name,
            repo: storage::repo_info(path).map(RepoInfoDto::from),
            trusted: trust_review.is_none(),
            needs_trust: loaded.origin == config::Origin::Project
                && !trust::dangerous(&loaded.settings).is_empty(),
            trust_review,
            config_source: loaded.source.as_ref().map(|p| p.display().to_string()),
            save_path: loaded.save_path.display().to_string(),
        }
    }

    // -------------------------------------------------------------------------
    // Workflows & Dry-Run Preview
    // -------------------------------------------------------------------------

    pub fn save_workflow(&self, req: SaveWorkflowRequest) -> Result<ProjectSettingsDto> {
        let path = catalog::check_project(Path::new(&req.project))?;
        let loaded = config::load_config(&path, self.explicit_config().as_deref())?;
        let save_path = loaded.save_path.clone();
        let mut settings = loaded.safe();
        if let Some(existing) = settings
            .workflows
            .iter_mut()
            .find(|w| w.name == req.workflow.name)
        {
            *existing = req.workflow;
        } else {
            settings.workflows.push(req.workflow);
        }
        // Puts back sections held out until trust, then validates, as the TUI.
        settings.save(&save_path)?;
        self.open_project(&path.display().to_string())
    }

    pub fn preview_run(
        &self,
        project: &str,
        workflow_name: &str,
        task: &str,
    ) -> Result<PreviewDto> {
        let path = catalog::check_project(Path::new(project))?;
        let loaded = config::load_config(&path, self.explicit_config().as_deref())?;
        let settings = loaded.safe();
        let wf = find_workflow(&settings, workflow_name)?;
        let text = engine::preview(&settings, wf, &path, task)?;
        Ok(PreviewDto {
            workflow: wf.name.clone(),
            text,
        })
    }

    // -------------------------------------------------------------------------
    // Runs & Lifecycle
    // -------------------------------------------------------------------------

    pub fn list_runs(&self, project: &str) -> Result<Vec<RunListItem>> {
        let path = catalog::check_project(Path::new(project))?;
        let live: HashMap<String, _> = self
            .hub
            .snapshots(Some(&path))
            .into_iter()
            .map(|s| (s.run.id.clone(), s))
            .collect();

        let entries = history::list(&path)?;
        let mut out = Vec::with_capacity(entries.len());
        let mut seen = std::collections::HashSet::new();

        for entry in entries {
            let history::Entry::Summary(summary) = entry else {
                continue;
            };
            seen.insert(summary.id.clone());
            if let Some(snap) = live.get(&summary.id).filter(|s| s.active) {
                out.push(RunListItem {
                    summary: history::RunSummary::from(&snap.run),
                    active: snap.active,
                    interactive_live: snap.interactive_live,
                    has_detached_terminal: engine::detached_terminal(&snap.run).is_some(),
                    has_ready_handoff: snap.ready_handoff.is_some(),
                });
            } else {
                let has_ready_handoff = live
                    .get(&summary.id)
                    .is_some_and(|s| s.ready_handoff.is_some());
                let has_detached = summary.status == Status::Running
                    && engine::load(&path, &summary.id)
                        .ok()
                        .and_then(|r| engine::detached_terminal(&r))
                        .is_some();
                out.push(RunListItem {
                    summary,
                    active: false,
                    interactive_live: false,
                    has_detached_terminal: has_detached,
                    has_ready_handoff,
                });
            }
        }

        // Include any in-memory runs not yet reflected in listing.
        for (id, snap) in live {
            if !seen.contains(&id) {
                out.insert(
                    0,
                    RunListItem {
                        summary: history::RunSummary::from(&snap.run),
                        active: snap.active,
                        interactive_live: snap.interactive_live,
                        has_detached_terminal: engine::detached_terminal(&snap.run).is_some(),
                        has_ready_handoff: snap.ready_handoff.is_some(),
                    },
                );
            }
        }
        Ok(out)
    }

    pub fn get_run(&self, project: &str, run_id: &str) -> Result<RunDetailDto> {
        let path = catalog::check_project(Path::new(project))?;
        if let Some(snap) = self.hub.snapshot(run_id)
            && snap.run.project == path
        {
            // The saved run is the truth once no worker drives it here: the
            // TUI or CLI may have changed it since.
            let run = if snap.active {
                snap.run
            } else {
                engine::load(&path, run_id)?
            };
            return Ok(build_run_detail(
                run,
                snap.active,
                snap.interactive_live,
                snap.ready_handoff,
                snap.logs,
                snap.last_outcome,
            ));
        }
        let run = engine::load(&path, run_id)?;
        Ok(build_run_detail(run, false, false, None, Vec::new(), None))
    }

    pub fn start_run(&self, req: StartRunRequest) -> Result<RunDetailDto> {
        ensure!(!req.task.trim().is_empty(), "Task description is required");
        let path = catalog::check_project(Path::new(&req.project))?;
        let explicit = self.explicit_config();
        let loaded = config::load_config(&path, explicit.as_deref())?;
        let settings = loaded.safe();
        let wf = find_workflow(&settings, &req.workflow)?;
        // Creating a run can add a worktree: quitting halfway would leave it.
        let _write = self.begin_checkout_write()?;
        let placement = if req.worktree {
            engine::Placement::Worktree
        } else {
            engine::Placement::Project
        };
        let run = Run::create_with_attachments(
            &path,
            &settings,
            wf,
            req.task,
            placement,
            &req.attachments,
        )?;
        let id = run.id.clone();
        self.hub.drive_run(run, explicit)?;
        self.get_run(&path.display().to_string(), &id)
    }

    pub fn adopt_detached(&self, project: &str, cols: u16, rows: u16) -> Result<Vec<String>> {
        let path = catalog::check_project(Path::new(project))?;
        Ok(self
            .hub
            .adopt_detached(&path, cols, rows, self.explicit_config()))
    }

    pub fn cancel_run(&self, run_id: &str) -> Result<bool> {
        Ok(self.hub.cancel(run_id))
    }

    pub fn confirm_stage(&self, project: &str, run_id: &str) -> Result<RunDetailDto> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_idle_run(&path, run_id)?;
        ensure!(
            run.workflow
                .stages
                .get(run.cursor)
                .is_none_or(|s| s.role != Role::Ship),
            "A ship stage is confirmed from its preview"
        );
        // This same copy is commanded: a run that changed since is refused.
        self.command(&path, run, Cmd::Confirm, true)
    }

    pub fn retry_stage(&self, req: RetryStageRequest) -> Result<RunDetailDto> {
        let cmd = Cmd::Retry {
            interactive: req.interactive,
            model: req.model,
        };
        self.command_saved(&req.project, &req.run_id, cmd, true)
    }

    pub fn retry_candidate(
        &self,
        project: &str,
        run_id: &str,
        stage_id: &str,
        candidate_id: &str,
    ) -> Result<RunDetailDto> {
        let cmd = Cmd::RetryCandidate {
            stage: stage_id.to_owned(),
            candidate: candidate_id.to_owned(),
        };
        self.command_saved(project, run_id, cmd, true)
    }

    pub fn take_over(&self, project: &str, run_id: &str) -> Result<RunDetailDto> {
        self.command_saved(project, run_id, Cmd::TakeOver, false)
    }

    pub fn allow_repair(&self, project: &str, run_id: &str) -> Result<RunDetailDto> {
        self.command_saved(project, run_id, Cmd::AllowRepair, true)
    }

    pub fn edit_handoff(
        &self,
        project: &str,
        run_id: &str,
        summary: String,
    ) -> Result<RunDetailDto> {
        self.command_saved(project, run_id, Cmd::EditSummary(summary), false)
    }

    /// `command` on the saved run.
    fn command_saved(
        &self,
        project: &str,
        run_id: &str,
        cmd: Cmd,
        drive: bool,
    ) -> Result<RunDetailDto> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_idle_run(&path, run_id)?;
        self.command(&path, run, cmd, drive)
    }

    /// Applies `cmd` to `run` under its run lock, as the TUI does
    /// (`engine::authorize_replay`, then `Run::command`), then drives the run
    /// or just publishes it. Refused if the saved run changed since `run` was
    /// loaded, so checks made on `run` hold.
    fn command(&self, path: &Path, mut run: Run, cmd: Cmd, drive: bool) -> Result<RunDetailDto> {
        let explicit = self.explicit_config();
        let id = run.id.clone();
        engine::authorize_replay(&mut run, explicit.as_deref(), |_| {})?;
        run.command(cmd)?;
        if drive {
            self.hub.drive_run(run, explicit)?;
        } else {
            self.hub.update_idle(run)?;
        }
        self.get_run(&path.display().to_string(), &id)
    }

    pub fn fork_run(&self, req: ForkRunRequest) -> Result<RunDetailDto> {
        let path = catalog::check_project(Path::new(&req.project))?;
        let explicit = self.explicit_config();
        let loaded = config::load_config(&path, explicit.as_deref())?;
        let settings = loaded.safe();
        let _write = self.begin_checkout_write()?;
        let forked = history::fork(&path, &settings, &req.run_id, &req.stage_id, req.model)?;
        let new_id = forked.id.clone();
        self.hub.drive_run(forked, explicit)?;
        self.get_run(&path.display().to_string(), &new_id)
    }

    /// Every stage and fan-out candidate attempt's output, in the order they
    /// started, read from each attempt's stdout.log: what the Activity graph
    /// draws, whether or not this app drove the run.
    pub fn run_activity(&self, project: &str, run_id: &str) -> Result<RunActivityDto> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_any_run(&path, run_id)?;
        let mut out = Vec::new();
        for (index, state) in run.stages.iter().enumerate() {
            let Some(stage) = run.workflow.stages.get(index) else {
                continue;
            };
            // A fan-out stage's own attempts are its rounds; its candidates,
            // current and discarded by a rewind, did the work.
            let named = |p: &str| (!p.is_empty()).then(|| p.to_owned());
            let own = state
                .attempts
                .iter()
                .filter(|_| stage.fan_out.is_none())
                .map(|a| (None, stage.harness.as_str(), named(&stage.provider), a));
            let candidates = state.candidate_attempts().map(|(c, a)| {
                (
                    Some(c.id.clone()),
                    c.harness.as_str(),
                    named(&c.provider),
                    a,
                )
            });
            for (candidate, harness, provider, a) in own.chain(candidates) {
                out.push((
                    a.started_at,
                    ActivityAttemptDto {
                        stage: index,
                        candidate,
                        number: a.number,
                        harness: harness.to_owned(),
                        model: a.model.clone(),
                        status: a.status,
                        started_at: a.started_at.to_rfc3339(),
                        finished_at: a.finished_at.map(|t| t.to_rfc3339()),
                        usage: a.usage,
                        format: model_router::events::attempt_kind(&run, harness, a)
                            .name()
                            .to_owned(),
                        provider,
                        // A running attempt's last line may be half written.
                        events: model_router::events::saved_events(
                            &run,
                            harness,
                            a,
                            a.finished_at.is_some(),
                        )
                        .map(|events| {
                            events
                                .into_iter()
                                .map(|e| ActivityEventDto {
                                    offset: e.offset,
                                    plain: e.plain,
                                    lines: e.lines,
                                })
                                .collect()
                        }),
                        handoff: attempt_handoff(&run, stage.role == Role::Ship, a),
                        checks_only: stage.checks_only(),
                        checks: a
                            .checks
                            .iter()
                            .map(|c| ActivityCheckDto {
                                command: c.command_line(),
                                status: c.status,
                                outcome: c.outcome(),
                            })
                            .collect(),
                    },
                ));
            }
        }
        out.sort_by_key(|(started, _)| *started);
        Ok(RunActivityDto {
            status: run.status,
            updated_at: run.updated_at,
            attempts: out.into_iter().map(|(_, a)| a).collect(),
        })
    }

    // -------------------------------------------------------------------------
    // Diffs, Handoffs & Worktree Apply
    // -------------------------------------------------------------------------

    pub fn get_run_diff(
        &self,
        project: &str,
        run_id: &str,
        stage_id: Option<&str>,
    ) -> Result<RunDiffDto> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_any_run(&path, run_id)?;
        let (from_tree, to_tree) = if let Some(sid) = stage_id {
            let idx = run
                .workflow
                .stages
                .iter()
                .position(|s| s.id == sid)
                .with_context(|| format!("Stage {sid} not found in run {run_id}"))?;
            let state = &run.stages[idx];
            let att = state.attempts.last();
            (
                att.and_then(|a| a.tree_before.clone()),
                att.and_then(|a| a.tree_after.clone()),
            )
        } else {
            match run.change_range() {
                Ok((from, to)) => (Some(from.to_owned()), Some(to.to_owned())),
                Err(note) => {
                    return Ok(RunDiffDto {
                        run_id: run.id,
                        from_tree: None,
                        to_tree: None,
                        files: Vec::new(),
                        patch: String::new(),
                        note: Some(note.to_owned()),
                    });
                }
            }
        };

        let (Some(from), Some(to)) = (from_tree.as_deref(), to_tree.as_deref()) else {
            return Ok(RunDiffDto {
                run_id: run.id,
                from_tree,
                to_tree,
                files: Vec::new(),
                patch: String::new(),
                note: Some("No Git snapshots recorded for this range".into()),
            });
        };

        let files = snapshot::change_statuses(&run.workspace, from, to)?
            .into_iter()
            .map(|(status, path)| DiffFileDto {
                status: status.letter().to_string(),
                path,
            })
            .collect();
        let patch = snapshot::patch(&run.workspace, from, to, MAX_DIFF_BYTES)?;
        Ok(RunDiffDto {
            run_id: run.id,
            from_tree,
            to_tree,
            files,
            patch,
            note: None,
        })
    }

    pub fn get_handoffs(&self, project: &str, run_id: &str) -> Result<Vec<StageHandoffDto>> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_any_run(&path, run_id)?;
        let mut out = Vec::with_capacity(run.workflow.stages.len());
        for (stage, state) in run.workflow.stages.iter().zip(run.stages.iter()) {
            out.push(StageHandoffDto {
                stage_id: stage.id.clone(),
                stage_name: stage.name.clone(),
                role: stage.role.label().to_owned(),
                handoff: state.handoff.clone(),
            });
        }
        Ok(out)
    }

    pub fn apply_worktree_plan(&self, project: &str, run_id: &str) -> Result<ApplyPlanDto> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_idle_run(&path, run_id)?;
        let plan = engine::apply_worktree_plan(&run)?;
        let preview = plan.preview();
        let files = plan
            .files
            .iter()
            .map(|f| trust::escape_line(&f.path))
            .collect();
        Ok(ApplyPlanDto {
            run_id: run.id,
            digest: plan.digest(),
            preview,
            files,
        })
    }

    pub fn apply_worktree(
        &self,
        project: &str,
        run_id: &str,
        check_only: bool,
        approved_digest: &str,
    ) -> Result<ApplyResultDto> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_idle_run(&path, run_id)?;
        let _write = (!check_only)
            .then(|| self.begin_checkout_write())
            .transpose()?;
        let (plan, applied) = engine::apply_worktree(&run, check_only, Some(approved_digest))?;
        let summary = match applied {
            fanout::Applied::Clean => "The patch applies cleanly.".to_owned(),
            fanout::Applied::Merged => {
                "The patch applies with a 3-way merge with changes made since the run started."
                    .to_owned()
            }
            // As `model-router apply`: a conflict is an error, and the
            // checkout is left unchanged.
            fanout::Applied::Conflict(files) => anyhow::bail!(
                "The changes conflict with your checkout ({}); it was left unchanged",
                files.join(", ")
            ),
        };
        Ok(ApplyResultDto {
            run_id: run.id,
            applied_files: plan.files.len(),
            check_only,
            summary,
        })
    }

    // -------------------------------------------------------------------------
    // Ship (Preview + Digest-Bound Confirmation)
    // -------------------------------------------------------------------------

    /// The ship plan to preview: a ship stage's saved plan when one awaits
    /// confirmation, else a new ad-hoc plan for a completed run, planned
    /// under the run and workspace locks.
    pub fn ship_plan(&self, project: &str, run_id: &str) -> Result<ShipPlanDto> {
        let path = catalog::check_project(Path::new(project))?;
        self.ensure_idle(run_id)?;
        let run = engine::load(&path, run_id)?;
        if let Some((plan, dir)) = awaiting_ship_plan(&run)? {
            return Ok(ship_plan_dto(&run, &plan, dir, true));
        }
        let (plan, dir) = ship::plan_ad_hoc(&path, run_id)?;
        let dto = ship_plan_dto(&run, &plan, dir.clone(), false);
        self.ship_plans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                (path, run.id),
                CachedShipPlan {
                    digest: dto.digest.clone(),
                    plan,
                    dir,
                },
            );
        Ok(dto)
    }

    /// Confirms the ship stage's plan the user previewed (`approved_digest`)
    /// and drives the run on to commit it.
    pub fn ship_confirm_stage(
        &self,
        project: &str,
        run_id: &str,
        approved_digest: &str,
    ) -> Result<RunDetailDto> {
        let path = catalog::check_project(Path::new(project))?;
        let run = self.load_idle_run(&path, run_id)?;
        // Checked under the run lock, against the plan it confirms.
        let cmd = Cmd::ConfirmShip(approved_digest.to_owned());
        self.command(&path, run, cmd, true)
    }

    /// Ships the ad-hoc plan the user previewed (`approved_digest`), under
    /// the run and workspace locks and after `before_ship` hooks.
    pub fn ship_apply<F>(
        &self,
        project: &str,
        run_id: &str,
        approved_digest: &str,
        on_log: F,
    ) -> Result<ship::Outcome>
    where
        F: FnMut(String),
    {
        let path = catalog::check_project(Path::new(project))?;
        self.ensure_idle(run_id)?;
        let key = (path.clone(), run_id.to_owned());
        let cached = {
            let mut plans = self.ship_plans.lock().unwrap_or_else(|e| e.into_inner());
            let cached = plans.get(&key).with_context(|| {
                format!("No pending ship plan for run {run_id}; generate a ship preview first")
            })?;
            ensure!(
                cached.digest == approved_digest,
                "Ship plan digest changed since preview; regenerate and re-confirm the ship preview"
            );
            plans.remove(&key).expect("checked above")
        };
        let _write = self.begin_checkout_write()?;
        ship::apply_ad_hoc(
            &path,
            run_id,
            &cached.plan,
            &cached.dir,
            &self.quitting,
            on_log,
        )
    }

    // -------------------------------------------------------------------------
    // Interactive PTY Bridge (Ghostty WASM)
    // -------------------------------------------------------------------------

    /// Starts (if not yet live) an interactive stage and attaches a coalesced
    /// [`TerminalPump`] streaming [`TerminalFrame`]s to `emit`, replacing any
    /// earlier attachment. Returns the attach id that later calls name, so a
    /// stale view cannot write to, or detach, its replacement.
    pub fn pty_attach<F>(
        &self,
        project: &str,
        run_id: &str,
        cols: u16,
        rows: u16,
        enforce_ack: bool,
        emit: F,
    ) -> Result<u64>
    where
        F: FnMut(TerminalFrame) -> bool + Send + 'static,
    {
        let path = catalog::check_project(Path::new(project))?;
        let explicit = self.explicit_config();
        match self.hub.snapshot(run_id) {
            Some(snap) if snap.active => {}
            _ => self
                .hub
                .adopt(engine::load(&path, run_id)?, explicit.clone()),
        }

        // Read before taking `pumps`: a slow log read must not hold up input.
        let history = self
            .latest_attempt_stdout(&path, run_id)
            .and_then(crate::pty_bridge::read_history);

        // Held throughout, so two attaches cannot both install a pump.
        let mut pumps = self.pumps.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, old)) = pumps.remove(run_id) {
            old.stop();
        }

        let session = self.hub.start_interactive(run_id, cols, rows, explicit)?;
        let cancel = self
            .hub
            .cancel_handle(run_id)
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));

        let pump = Arc::new(TerminalPump::start(
            run_id.to_owned(),
            &session,
            (cols, rows),
            cancel,
            history,
            enforce_ack,
            emit,
        )?);
        let id = self.next_attach.fetch_add(1, Ordering::Relaxed);
        pumps.insert(run_id.to_owned(), (id, pump));
        Ok(id)
    }

    fn pump(&self, run_id: &str, attach_id: u64) -> Option<Arc<TerminalPump>> {
        self.pumps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(run_id)
            .filter(|(id, _)| *id == attach_id)
            .map(|(_, pump)| Arc::clone(pump))
    }

    /// Writes all of `bytes`, waiting while the harness's input queue is
    /// full, so a large paste arrives whole and in order.
    pub fn pty_write(&self, run_id: &str, attach_id: u64, bytes: &[u8]) -> Result<usize> {
        let pump = self
            .pump(run_id, attach_id)
            .with_context(|| format!("This terminal view of run {run_id} was replaced"))?;
        let deadline = std::time::Instant::now() + INPUT_WAIT;
        let mut written = 0;
        while written < bytes.len() {
            written += pump.write_input(&bytes[written..]);
            if written == bytes.len() {
                break;
            }
            ensure!(!pump.stopped(), "The terminal closed while sending input");
            ensure!(
                std::time::Instant::now() < deadline,
                "The agent stopped reading input; {written} of {} bytes were sent",
                bytes.len()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(written)
    }

    pub fn pty_ack(&self, run_id: &str, attach_id: u64, seq: u64) {
        if let Some(pump) = self.pump(run_id, attach_id) {
            pump.ack(seq);
        }
    }

    pub fn pty_resize(&self, run_id: &str, attach_id: u64, cols: u16, rows: u16) -> Result<bool> {
        let pump = self
            .pump(run_id, attach_id)
            .with_context(|| format!("This terminal view of run {run_id} was replaced"))?;
        Ok(pump.resize(cols, rows))
    }

    /// Detaches the UI pump `attach_id`. When `release_host` is true, also
    /// releases the interactive harness into `__pty-host` so it keeps running
    /// in the background (and can be reattached from TUI `mr` or Desktop
    /// later). A stale attach id does nothing.
    pub fn pty_detach(&self, run_id: &str, attach_id: u64, release_host: bool) -> bool {
        {
            // Stopped under the lock, so a new attach finds the session free.
            let mut pumps = self.pumps.lock().unwrap_or_else(|e| e.into_inner());
            if pumps.get(run_id).is_none_or(|(id, _)| *id != attach_id) {
                return false;
            }
            // Before the harness starts (`before_stage` hooks) nothing can be
            // released: keep the view attached rather than leave the harness
            // to start inside the app.
            if release_host && !self.hub.terminal(run_id).is_some_and(|s| s.live()) {
                return false;
            }
            if let Some((_, pump)) = pumps.remove(run_id) {
                pump.stop();
            }
        }
        if release_host {
            self.hub.release_interactive(run_id)
        } else {
            true
        }
    }

    pub fn pty_finish_with_handoff(&self, run_id: &str) -> bool {
        self.hub.finish_with_handoff(run_id)
    }

    // -------------------------------------------------------------------------
    // Harnesses, Catalogs, Stats & Schedules
    // -------------------------------------------------------------------------

    pub fn doctor(&self, project: &str) -> Result<DoctorBundleDto> {
        let path = catalog::check_project(Path::new(project))?;
        let loaded = config::load_config(&path, self.explicit_config().as_deref())?;
        let settings = loaded.safe();
        let reports = doctor::inspect_all(&settings, &path);
        let tools = doctor::inspect_tools(&path);
        let providers = doctor::inspect_providers(&settings);
        Ok(DoctorBundleDto {
            sandbox_line: doctor::sandbox_line(),
            tools_line: doctor::tools_line(&tools),
            providers_line: doctor::providers_line(&providers),
            pins_line: doctor::pins_line(&settings, &reports),
            auth_hints_line: doctor::auth_hints_line(&reports),
            reports,
        })
    }

    pub fn refresh_catalog(&self, project: &str, harness: &str) -> Result<CatalogDto> {
        let path = catalog::check_project(Path::new(project))?;
        let loaded = config::load_config(&path, self.explicit_config().as_deref())?;
        let settings = loaded.safe();
        let catalog = catalog::discover(harness, &settings, &path)?;
        Ok(CatalogDto::from_catalog(harness.to_owned(), catalog))
    }

    pub fn get_stats(&self, project: &str, all_projects: bool) -> Result<StatsDto> {
        let path = catalog::check_project(Path::new(project))?;
        let projects = stats::projects(&path, all_projects);
        let collected = stats::Stats::collect(&projects);
        let table = collected.table(None);
        let rows = collected
            .metrics
            .iter()
            .map(|m| StatsRowDto {
                role: m.role.label().to_owned(),
                harness: m.harness.clone(),
                model: m.model.clone(),
                runs: m.samples,
                success_rate: m.success_rate(),
                mean_retries: m.mean_retries(),
                repair_rate: m.repair_rate(),
                median_ms: m.median_seconds.map(|s| s * 1000),
                mean_usd: (m.cost_known > 0).then_some(m.cost_usd / m.cost_known as f64),
            })
            .collect();
        Ok(StatsDto {
            project: path.display().to_string(),
            table,
            rows,
        })
    }

    pub fn list_schedules(&self, project: &str) -> Result<Vec<ScheduleDto>> {
        let path = catalog::check_project(Path::new(project))?;
        // The settings approval checks against, as in the TUI and CLI. An
        // untrusted project still lists its schedules, none approvable.
        let settings = schedules::trusted_settings(&path).ok();
        let store = schedules::load(&path)?;
        let now = chrono::Utc::now();
        Ok(store
            .schedules
            .iter()
            .map(|s| ScheduleDto {
                id: s.id.clone(),
                workflow: s.workflow.clone().unwrap_or_else(|| "default".into()),
                task: s.task.clone(),
                trigger: s.trigger.describe(),
                enabled: s.enabled,
                approved: settings
                    .as_ref()
                    .is_some_and(|c| schedules::approved(&path, s, c)),
                digest: settings
                    .as_ref()
                    .and_then(|c| schedules::digest(&path, s, c).ok()),
                next_due: schedules::next_due(s, now).map(|t| t.to_rfc3339()),
                last_run: s.occurrences.last().and_then(|o| o.run.clone()),
            })
            .collect())
    }

    /// Approves the schedule definition the user was shown (`digest`).
    pub fn approve_schedule(
        &self,
        project: &str,
        schedule_id: &str,
        digest: &str,
    ) -> Result<ScheduleDto> {
        let path = catalog::check_project(Path::new(project))?;
        let schedule = schedules::approve(&path, schedule_id, Some(digest))?;
        let settings = schedules::trusted_settings(&path)?;
        let now = chrono::Utc::now();
        Ok(ScheduleDto {
            id: schedule.id.clone(),
            workflow: schedule
                .workflow
                .clone()
                .unwrap_or_else(|| "default".into()),
            task: schedule.task.clone(),
            trigger: schedule.trigger.describe(),
            enabled: schedule.enabled,
            approved: schedules::approved(&path, &schedule, &settings),
            digest: schedules::digest(&path, &schedule, &settings).ok(),
            next_due: schedules::next_due(&schedule, now).map(|t| t.to_rfc3339()),
            last_run: schedule.occurrences.last().and_then(|o| o.run.clone()),
        })
    }

    // -------------------------------------------------------------------------
    // App Lifecycle & Badges
    // -------------------------------------------------------------------------

    pub fn quit_status(&self) -> QuitStatusDto {
        QuitStatusDto {
            // A ship or apply in progress counts as a run: quitting waits.
            active_runs: self.hub.active_count()
                + *self
                    .checkout_writes
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()),
            live_terminals: self.hub.live_terminal_count(),
            attention_count: self.hub.attention_count(),
        }
    }

    /// Gracefully shuts down active desktop runs. When `leave_interactive_running`
    /// is true, interactive harnesses are released into `__pty-host` so the user
    /// can reattach from TUI `mr` or a later desktop launch.
    /// Runs once; later calls (such as window destruction after
    /// `confirm_shutdown`) wait for it to finish, then do nothing.
    pub fn shutdown(&self, leave_interactive_running: bool) -> Vec<String> {
        self.quitting.store(true, Ordering::Relaxed);
        let mut done = self.shut_down.lock().unwrap_or_else(|e| e.into_inner());
        if std::mem::replace(&mut *done, true) {
            return Vec::new();
        }
        // First, so no run or terminal starts after the cancellation below.
        self.hub.close();
        let pumps: Vec<Arc<TerminalPump>> = self
            .pumps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, (_, p))| p)
            .collect();
        for pump in pumps {
            pump.stop();
        }
        let released = if leave_interactive_running {
            self.hub.release_all_interactive()
        } else {
            Vec::new()
        };
        self.hub.cancel_all();
        // A ship stage ignores cancellation once it applies; give it longer.
        let shipping_stage = |hub: &SessionHub| {
            hub.snapshots(None).iter().any(|s| {
                s.active
                    && s.run
                        .workflow
                        .stages
                        .get(s.run.cursor)
                        .is_some_and(|stage| stage.role == Role::Ship)
            })
        };
        if !self.hub.wait_idle(SHUTDOWN_GRACE) && shipping_stage(&self.hub) {
            let _ = self.hub.wait_idle(WRITE_GRACE);
        }
        // Ship hooks stop on `quitting`; the commit, branch, and an apply's
        // patch can't be stopped halfway. Past the grace only a slow secret
        // scanner, push, or PR request is left.
        let (count, finished) = &self.checkout_writes;
        let writes = count.lock().unwrap_or_else(|e| e.into_inner());
        let _ = finished
            .wait_timeout_while(writes, WRITE_GRACE, |n| *n > 0)
            .unwrap_or_else(|e| e.into_inner());
        released
    }

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    /// Counts a ship or apply writing to a checkout until the guard drops.
    /// Counted under the shutdown lock: once shutdown starts, none begins.
    fn begin_checkout_write(&self) -> Result<CheckoutWrite<'_>> {
        let done = self.shut_down.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!*done, "Model Router is quitting; nothing was changed");
        *self
            .checkout_writes
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner()) += 1;
        Ok(CheckoutWrite(&self.checkout_writes))
    }

    fn ensure_idle(&self, run_id: &str) -> Result<()> {
        ensure!(
            !self.hub.snapshot(run_id).is_some_and(|s| s.active),
            "Run {run_id} is currently active"
        );
        Ok(())
    }

    /// The saved run, after checking no worker drives it here.
    fn load_idle_run(&self, project: &Path, run_id: &str) -> Result<Run> {
        self.ensure_idle(run_id)?;
        engine::load(project, run_id)
    }

    /// The live copy of an active run, else the saved run.
    fn load_any_run(&self, project: &Path, run_id: &str) -> Result<Run> {
        if let Some(snap) = self.hub.snapshot(run_id)
            && snap.active
            && snap.run.project == project
        {
            return Ok(snap.run);
        }
        engine::load(project, run_id)
    }

    /// The running attempt's `stdout.log`, opened without following links:
    /// a sandboxed stage can write its attempt directory.
    fn latest_attempt_stdout(&self, project: &Path, run_id: &str) -> Option<std::fs::File> {
        let run = self.load_any_run(project, run_id).ok()?;
        let att = run.stages.get(run.cursor)?.attempts.last()?;
        if att.status != Status::Running {
            return None;
        }
        let relative = att.directory.strip_prefix(&run.directory).ok()?;
        storage::open_beneath(&run.directory, &relative.join("stdout.log")).ok()
    }
}

fn find_workflow<'a>(settings: &'a Settings, name: &str) -> Result<&'a config::Workflow> {
    if name.trim().is_empty() {
        return settings
            .workflows
            .first()
            .context("No workflows configured");
    }
    settings
        .workflows
        .iter()
        .find(|w| w.name == name)
        .with_context(|| format!("Workflow '{name}' not found"))
}

/// Uncounts a checkout write when dropped, even if it panicked, or shutdown
/// would wait the whole grace for it.
struct CheckoutWrite<'a>(&'a (Mutex<usize>, Condvar));

impl Drop for CheckoutWrite<'_> {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.1.notify_all();
    }
}

/// The saved plan of the ship stage awaiting confirmation, if any.
fn awaiting_ship_plan(run: &Run) -> Result<Option<(ship::Plan, PathBuf)>> {
    let awaiting = run.status == Status::AwaitingConfirmation
        && run
            .workflow
            .stages
            .get(run.cursor)
            .is_some_and(|s| s.role == Role::Ship);
    if !awaiting {
        return Ok(None);
    }
    let dir = run.stages[run.cursor]
        .attempts
        .last()
        .context("This ship stage has no plan")?
        .directory
        .clone();
    // The run directory lives in the workspace, which anyone who prepared
    // the repository controls: open the plan without following links,
    // read a bounded amount, and check it belongs to this run.
    let relative = dir
        .strip_prefix(&run.directory)
        .context("This ship stage's attempt is outside its run")?
        .join("plan.json");
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(
            storage::open_beneath(&run.directory, &relative)?,
            MAX_PLAN_BYTES,
        ),
        &mut bytes,
    )?;
    let plan: ship::Plan = serde_json::from_slice(&bytes).context("Parse the ship plan")?;
    ensure!(
        plan.run == run.id && plan.workspace == run.workspace,
        "This ship plan belongs to another run or workspace"
    );
    Ok(Some((plan, dir)))
}

/// The diff from `head` to `tree` in `workspace`, or nothing unless both are
/// Git object names: they come from a saved plan and reach Git's command
/// line, where `--output=<file>` would write a file.
fn plan_patch(workspace: &Path, head: &str, tree: &str) -> String {
    let object =
        |name: &str| matches!(name.len(), 40 | 64) && name.bytes().all(|b| b.is_ascii_hexdigit());
    if !(object(head) && object(tree)) {
        return String::new();
    }
    snapshot::patch(workspace, head, tree, MAX_DIFF_BYTES).unwrap_or_default()
}

fn ship_plan_dto(
    run: &Run,
    plan: &ship::Plan,
    dir: PathBuf,
    stage_confirmation: bool,
) -> ShipPlanDto {
    // The diff of exactly what the plan commits: its start commit against
    // its approved tree.
    let patch = plan_patch(&run.workspace, &plan.head, &plan.tree);
    ShipPlanDto {
        run_id: run.id.clone(),
        digest: plan.digest(),
        preview: plan.preview(),
        // Shown as is in the dialog: escaped as the preview is.
        branch: trust::escape_line(&plan.branch),
        base: trust::escape_line(&plan.from),
        commit_message: trust::escape_lines(&plan.message),
        files: plan
            .files
            .iter()
            .map(|f| trust::escape_line(&f.path))
            .collect(),
        push: plan.push.is_some(),
        push_remote: plan.push.as_deref().map(trust::escape_line),
        warnings: plan
            .warnings
            .iter()
            .map(|w| trust::escape_line(w))
            .collect(),
        pull_request: plan.pr.is_some(),
        flagged_git_config: plan.git_config.clone(),
        plan_dir: dir,
        patch,
        stage_confirmation,
    }
}

fn review_to_dto(loaded: &config::Loaded, review: &trust::Review) -> TrustReviewDto {
    TrustReviewDto {
        project: review.project.display().to_string(),
        source: loaded
            .source
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| ".model-router.toml".into()),
        items: review.display_items(),
        text: review.text(),
        digest: review.digest.clone(),
    }
}

fn map_outcome(res: std::result::Result<Action, String>) -> RunOutcomeDto {
    match res {
        Ok(Action::Complete) => RunOutcomeDto::Complete,
        Ok(Action::Interactive) => RunOutcomeDto::Interactive,
        Ok(Action::Confirm) => RunOutcomeDto::Confirm,
        Ok(Action::Stopped) => RunOutcomeDto::Stopped,
        Err(message) => RunOutcomeDto::Error { message },
    }
}

fn build_run_detail(
    run: Run,
    active: bool,
    interactive_live: bool,
    ready_handoff: Option<model_router::handoff::Handoff>,
    logs: Vec<String>,
    last_outcome: Option<std::result::Result<Action, String>>,
) -> RunDetailDto {
    let pricing = cost::Pricing::load(&run.project);
    let total = cost::run_total(&run, &pricing);
    let cost_summary = CostSummaryDto {
        tokens: total.tokens,
        usd: total.known().then_some(total.usd),
        text: total.text(),
        short: total.short(),
    };
    let has_detached_terminal = engine::detached_terminal(&run).is_some();
    let ship_outcomes = ship::outcomes(&run);
    let repair_blocked = run.repair_blocked();
    let has_session = run
        .workflow
        .stages
        .get(run.cursor)
        .is_some_and(|s| s.fan_out.is_none() && s.launches_harness());
    RunDetailDto {
        repair_blocked,
        has_session,
        run,
        active,
        interactive_live,
        has_detached_terminal,
        ready_handoff,
        logs,
        last_outcome: last_outcome.map(map_outcome),
        cost_summary,
        ship_outcomes,
    }
}

pub(crate) fn default_provider_env_keys() -> Vec<String> {
    // Keys harnesses read themselves (as `doctor` checks), then every
    // built-in provider's key.
    let mut keys: Vec<String> = [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "CURSOR_API_KEY",
        "AMP_API_KEY",
        "COPILOT_GITHUB_TOKEN",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "XAI_API_KEY",
        "DEEPSEEK_API_KEY",
        "GROQ_API_KEY",
        "MISTRAL_API_KEY",
        "TOGETHER_API_KEY",
        "GH_TOKEN",
        "GITHUB_TOKEN",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    for provider in model_router::providers::builtins().into_values() {
        if !provider.api_key_env.is_empty() && !keys.contains(&provider.api_key_env) {
            keys.push(provider.api_key_env);
        }
    }
    keys
}

/// What `attempt` handed on, from its own directory, opened beneath the run
/// directory without following links, like its output (a sandboxed stage can
/// write its attempt directory). Read as the file streams by, keeping only
/// what's shown: a handoff listing many files can run past a megabyte.
///
/// A harness or checks-only attempt: the summary of its handoff.json, once
/// its record says the router accepted (or wrote) one; a draft a harness left
/// there isn't one. A
/// ship attempt writes none: what it shipped (ship.json), or else what it
/// previewed (plan.json).
fn attempt_handoff(
    run: &Run,
    ship: bool,
    attempt: &model_router::engine::Attempt,
) -> Option<String> {
    use serde::de::{DeserializeOwned, IgnoredAny};
    fn read<T: DeserializeOwned>(
        run: &Run,
        attempt: &model_router::engine::Attempt,
        name: &str,
    ) -> Option<T> {
        use std::io::Read;
        let dir = attempt.directory.strip_prefix(&run.directory).ok()?;
        let file = storage::open_beneath(&run.directory, &dir.join(name)).ok()?;
        serde_json::from_reader(std::io::BufReader::new(file.take(64 << 20))).ok()
    }
    #[derive(serde::Deserialize)]
    struct Summary {
        summary: String,
    }
    #[derive(serde::Deserialize)]
    struct Preview {
        branch: String,
        files: Vec<IgnoredAny>,
    }
    if !ship {
        attempt.handoff_source?;
        return read::<Summary>(run, attempt, "handoff.json").map(|h| h.summary);
    }
    if let Some(outcome) = read::<ship::Outcome>(run, attempt, "ship.json") {
        let verb = if outcome.error.is_some() {
            "Ship stopped"
        } else {
            "Shipped"
        };
        return Some(format!("{verb}. {}", outcome.lines().join(" · ")));
    }
    read::<Preview>(run, attempt, "plan.json").map(|p| {
        let n = p.files.len();
        format!(
            "Previewed a commit of {n} {} on {}",
            if n == 1 { "file" } else { "files" },
            p.branch
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ENV_LOCK;

    #[test]
    fn plan_patch_passes_no_option_to_git() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ]);
        let marker = dir.path().join("written-by-git");
        let option = format!("--output={}", marker.display());
        let head = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(dir.path())
            .output()
            .unwrap()
            .stdout;
        let head = String::from_utf8(head).unwrap().trim().to_owned();
        assert_eq!(plan_patch(dir.path(), &option, &head), "");
        assert_eq!(plan_patch(dir.path(), &head, &option), "");
        assert!(!marker.exists(), "a saved plan made Git write a file");
    }

    #[test]
    fn opens_project_and_generates_redacted_preview() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = tempfile::tempdir().unwrap();
        // SAFETY: serialized via ENV_LOCK across tests.
        unsafe {
            std::env::set_var("MODEL_ROUTER_CONFIG_DIR", cfg_dir.path());
        }
        let svc = DesktopService::new(None);
        let opened = svc.open_project(&dir.path().display().to_string()).unwrap();
        assert!(opened.project.trusted);
        assert!(!opened.settings.workflows.is_empty());

        let wf_name = opened.settings.workflows[0].name.clone();
        let preview = svc
            .preview_run(&dir.path().display().to_string(), &wf_name, "Add unit test")
            .unwrap();
        assert!(preview.text.contains("Add unit test"));
    }

    #[test]
    fn saving_a_global_workflow_keeps_global_definitions_out_of_the_project() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = tempfile::tempdir().unwrap();
        // SAFETY: serialized via ENV_LOCK across tests.
        unsafe {
            std::env::set_var("MODEL_ROUTER_CONFIG_DIR", cfg_dir.path());
        }
        std::fs::write(
            cfg_dir.path().join("config.toml"),
            r#"
version = 2

[adapters.custom]
command = "python3"
args = ["-c", "print('hi')"]

[providers.gw]
base_url = "https://gw.example/v1"
api_key_env = "GW_KEY"

[[workflows]]
name = "Global flow"
[[workflows.stages]]
id = "build"
name = "Build"
harness = "custom"
model = "mock-1"

[[workflows]]
name = "Other"
[[workflows.stages]]
id = "only"
name = "Only"
harness = "custom"
model = "mock-1"
"#,
        )
        .unwrap();
        let project = dir.path().display().to_string();
        let project_file = dir.path().join(".model-router.toml");
        let svc = DesktopService::new(None);
        let save = |model: &str| {
            let opened = svc.open_project(&project).unwrap();
            let mut workflow = opened.settings.workflows[0].clone();
            workflow.stages[0].model = model.into();
            svc.save_workflow(SaveWorkflowRequest {
                project: project.clone(),
                workflow,
            })
            .unwrap()
        };

        // The first save creates the project file; the second merges into it.
        for model in ["mock-2", "mock-3"] {
            let saved = save(model);
            let text = std::fs::read_to_string(&project_file).unwrap();
            assert!(
                !text.contains("[adapters.") && !text.contains("[providers"),
                "{text}"
            );
            assert!(
                saved.project.trusted && !saved.project.needs_trust,
                "{text}"
            );
            let names: Vec<_> = saved.settings.workflows.iter().map(|w| &w.name).collect();
            assert_eq!(names, ["Global flow", "Other"]);
            assert_eq!(saved.settings.workflows[0].stages[0].model, model);
            // The global definitions still apply underneath the project file.
            assert_eq!(saved.settings.adapters["custom"].command, "python3");
            assert!(saved.settings.providers.contains_key("gw"));
        }
    }

    #[test]
    fn untrusted_project_exposes_review_until_approved() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("MODEL_ROUTER_CONFIG_DIR", cfg_dir.path());
        }
        std::fs::write(
            dir.path().join(".model-router.toml"),
            r#"
version = 1

[adapters.custom]
command = "python3"
args = ["-c", "print('hi')"]

[[workflows]]
name = "custom"

[[workflows.stages]]
id = "check"
name = "Check"
role = "test"
harness = "custom"
model = "mock-1"
"#,
        )
        .unwrap();

        let svc = DesktopService::new(None);
        let opened = svc.open_project(&dir.path().display().to_string()).unwrap();
        assert!(!opened.project.trusted);
        let review = opened.project.trust_review.expect("expected trust review");
        assert!(!review.items.is_empty());

        let project = dir.path().display().to_string();
        // Approval binds to the reviewed config: a digest from before an
        // edit is refused and trusts nothing.
        let err = svc.trust_approve(&project, "stale-digest").unwrap_err();
        assert!(
            format!("{err:#}").contains("changed after you reviewed it"),
            "{err:#}"
        );
        assert!(!svc.open_project(&project).unwrap().project.trusted);

        let approved = svc.trust_approve(&project, &review.digest).unwrap();
        assert!(approved.project.trusted && approved.project.needs_trust);
        assert!(approved.project.trust_review.is_none());

        let revoked = svc.trust_revoke(&dir.path().display().to_string()).unwrap();
        assert!(!revoked.project.trusted);
    }
}
