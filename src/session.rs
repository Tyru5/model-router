//! Headless multi-run session runtime shared across UI frontends (desktop
//! shell, embedded servers, and future clients).
//!
//! Owns background worker threads for unattended (`engine::drive`) and
//! interactive (`engine::run_interactive`) runs, bounded log retention,
//! detached `__pty-host` adoption, graceful shutdown/release, and
//! [`engine::RunHost`] dispatch for delegated runs and schedules.

use crate::{
    engine::{self, Action, Event as RunEvent, Run, Status},
    handoff::Handoff,
    history, notify,
    process::InteractiveSession,
    storage,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, VecDeque},
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Maximum log lines kept in memory per run.
pub const MAX_LOG_LINES: usize = 2000;
/// Bounded per-subscriber event queue; a stalled UI drops events instead of
/// blocking run workers.
const SUBSCRIBER_QUEUE: usize = 1024;
/// Maximum line length retained per output line.
const MAX_LINE_CHARS: usize = 1500;

/// Events broadcast by [`SessionHub`] to UI subscribers.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// Updated run metadata/stage state.
    State { run_id: String, run: Box<Run> },
    /// Formatted output lines emitted by a stage or check.
    Output { run_id: String, lines: Vec<String> },
    /// A live interactive stage wrote or updated a valid structured handoff.
    InteractiveHandoff {
        run_id: String,
        handoff: Box<Handoff>,
    },
    /// An interactive PTY session is ready for attachment.
    TerminalReady { run_id: String },
    /// The worker thread driving this run finished.
    Done {
        run_id: String,
        run: Option<Box<Run>>,
        outcome: std::result::Result<Action, String>,
    },
}

/// Serializable point-in-time snapshot of a run tracked by [`SessionHub`].
#[derive(Debug, Clone)]
pub struct RunSnapshot {
    pub run: Run,
    pub active: bool,
    /// An interactive session exists for this run, from its creation until
    /// its worker ends, so a viewer can attach.
    pub interactive_live: bool,
    pub ready_handoff: Option<Handoff>,
    pub logs: Vec<String>,
    pub last_outcome: Option<std::result::Result<Action, String>>,
}

/// Live state for a run list, without the output and handoff payloads.
pub struct RunListState {
    pub run: Run,
    pub active: bool,
    pub interactive_live: bool,
    pub has_ready_handoff: bool,
}

struct Slot {
    run: Run,
    explicit_config: Option<PathBuf>,
    active: bool,
    cancel: Arc<AtomicBool>,
    terminal: Option<InteractiveSession>,
    ready_handoff: Option<Handoff>,
    logs: VecDeque<String>,
    last_outcome: Option<std::result::Result<Action, String>>,
}

impl Slot {
    fn new(run: Run, explicit_config: Option<PathBuf>) -> Self {
        Self {
            run,
            explicit_config,
            active: false,
            cancel: Arc::new(AtomicBool::new(false)),
            terminal: None,
            ready_handoff: None,
            logs: VecDeque::new(),
            last_outcome: None,
        }
    }

    fn push_output(&mut self, text: &str) -> Vec<String> {
        let mut added = Vec::new();
        for line in text.lines() {
            let line = storage::truncate(line, MAX_LINE_CHARS);
            while self.logs.len() >= MAX_LOG_LINES {
                self.logs.pop_front();
            }
            self.logs.push_back(line.clone());
            added.push(line);
        }
        added
    }

    fn snapshot(&self) -> RunSnapshot {
        RunSnapshot {
            run: self.run.clone(),
            active: self.active,
            // From the session's creation, not the harness start: before_stage
            // hooks run in between, and a viewer must stay attached through them.
            // `finish_worker` clears `terminal`.
            interactive_live: self.terminal.is_some(),
            ready_handoff: self.ready_handoff.clone(),
            logs: self.logs.iter().cloned().collect(),
            last_outcome: self.last_outcome.clone(),
        }
    }
}

#[derive(Default)]
struct Inner {
    slots: HashMap<String, Slot>,
    order: Vec<String>,
    subscribers: Vec<mpsc::SyncSender<SessionEvent>>,
    /// The `--config` of the app driving this hub, for runs started without
    /// one (such as delegated child runs from `HubRunHost`).
    default_config: Option<PathBuf>,
    /// Set by [`SessionHub::close`]: no new worker starts.
    closed: bool,
}

/// Thread-safe multi-project, multi-run session coordinator.
pub struct SessionHub {
    inner: Mutex<Inner>,
    idle: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn panicked(payload: &(dyn std::any::Any + Send)) -> String {
    let detail = payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into());
    format!("The run's driver panicked: {detail}. Inspect artifacts and retry explicitly")
}

impl SessionHub {
    /// Creates an empty session hub.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            idle: Condvar::new(),
        })
    }

    /// Sets the explicit config used by runs that bring none of their own.
    pub fn set_default_config(&self, explicit_config: Option<PathBuf>) {
        lock(&self.inner).default_config = explicit_config;
    }

    /// Subscribes to live [`SessionEvent`]s across all runs.
    pub fn subscribe(&self) -> mpsc::Receiver<SessionEvent> {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE);
        lock(&self.inner).subscribers.push(tx);
        rx
    }

    fn broadcast(&self, event: SessionEvent) {
        let mut inner = lock(&self.inner);
        inner.subscribers.retain(|tx| {
            !matches!(
                tx.try_send(event.clone()),
                Err(mpsc::TrySendError::Disconnected(_))
            )
        });
    }

    /// Registers an idle run in memory (or updates it if already idle).
    pub fn adopt(&self, run: Run, explicit_config: Option<PathBuf>) {
        let id = run.id.clone();
        let mut inner = lock(&self.inner);
        if let Some(slot) = inner.slots.get_mut(&id) {
            if !slot.active {
                slot.run = run;
                if explicit_config.is_some() {
                    slot.explicit_config = explicit_config;
                }
            }
        } else {
            inner.order.push(id.clone());
            inner.slots.insert(id, Slot::new(run, explicit_config));
        }
    }

    /// Replaces the stored state of an idle run (e.g. after `confirm`,
    /// `edit_handoff`, or `ship::confirm`) and notifies subscribers.
    pub fn update_idle(&self, run: Run) -> Result<()> {
        let id = run.id.clone();
        {
            let mut inner = lock(&self.inner);
            if let Some(slot) = inner.slots.get_mut(&id) {
                ensure!(!slot.active, "Run {id} is currently active");
                slot.run = run.clone();
                slot.ready_handoff = None;
            } else {
                inner.order.push(id.clone());
                inner.slots.insert(id.clone(), Slot::new(run.clone(), None));
            }
        }
        self.broadcast(SessionEvent::State {
            run_id: id,
            run: Box::new(run),
        });
        Ok(())
    }

    /// Starts driving `run` unattended on a background worker thread.
    pub fn drive_run(
        self: &Arc<Self>,
        mut run: Run,
        explicit_config: Option<PathBuf>,
    ) -> Result<()> {
        let id = run.id.clone();
        let (cancel, explicit_config) = {
            let mut inner = lock(&self.inner);
            ensure!(
                !inner.closed,
                "Model Router is quitting; run {id} was not started"
            );
            if let Some(slot) = inner.slots.get_mut(&id) {
                ensure!(!slot.active, "Run {id} is already running");
                slot.run = run.clone();
                if explicit_config.is_some() {
                    slot.explicit_config = explicit_config.clone();
                }
                let explicit = slot.explicit_config.clone();
                slot.active = true;
                slot.terminal = None;
                slot.ready_handoff = None;
                slot.last_outcome = None;
                slot.cancel.store(false, Ordering::Relaxed);
                let cancel = slot.cancel.clone();
                (cancel, explicit.or_else(|| inner.default_config.clone()))
            } else {
                let explicit = explicit_config.or_else(|| inner.default_config.clone());
                let mut slot = Slot::new(run.clone(), explicit.clone());
                slot.active = true;
                let cancel = slot.cancel.clone();
                inner.order.push(id.clone());
                inner.slots.insert(id.clone(), slot);
                (cancel, explicit)
            }
        };

        let hub = Arc::clone(self);
        let run_id = id.clone();
        let slot_id = id.clone();
        thread::Builder::new()
            .name(format!("mr-drive-{id}"))
            .spawn(move || {
                let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                    let mut emit = |event: RunEvent| hub.handle_event(&run_id, event);
                    let action =
                        engine::authorize_replay(&mut run, explicit_config.as_deref(), &mut emit)
                            .and_then(|()| engine::drive(&mut run, &cancel, emit))
                            .map_err(|e| format!("{e:#}"));
                    (run, action)
                }));
                hub.finish_worker(&id, outcome, |_| true);
            })
            .map_err(|e| self.spawn_failed(&slot_id, e))
            .context("Spawn run driver thread")?;
        Ok(())
    }

    /// Starts (or returns the already-live) interactive PTY session for `run_id`.
    pub fn start_interactive(
        self: &Arc<Self>,
        run_id: &str,
        cols: u16,
        rows: u16,
        explicit_config: Option<PathBuf>,
    ) -> Result<InteractiveSession> {
        let (mut run, cancel, explicit, session) = {
            let mut inner = lock(&self.inner);
            ensure!(!inner.closed, "Model Router is quitting");
            let default_config = inner.default_config.clone();
            let slot = inner
                .slots
                .get_mut(run_id)
                .with_context(|| format!("Run {run_id} is not loaded in session"))?;
            if let Some(existing) = &slot.terminal {
                return Ok(existing.clone());
            }
            ensure!(!slot.active, "Run {run_id} already has an active worker");
            ensure!(
                slot.run.status == Status::Interactive
                    || engine::detached_terminal(&slot.run).is_some(),
                "No interactive stage is ready for run {run_id}"
            );
            let session = InteractiveSession::new(cols, rows);
            slot.active = true;
            slot.ready_handoff = None;
            slot.last_outcome = None;
            slot.cancel.store(false, Ordering::Relaxed);
            slot.terminal = Some(session.clone());
            let explicit = explicit_config
                .or_else(|| slot.explicit_config.clone())
                .or(default_config);
            (slot.run.clone(), slot.cancel.clone(), explicit, session)
        };

        let hub = Arc::clone(self);
        let id = run_id.to_owned();
        let terminal = session.clone();
        let handoff_event = notify::NotifyEvent::interactive_handoff(&run);
        self.broadcast(SessionEvent::TerminalReady { run_id: id.clone() });

        thread::Builder::new()
            .name(format!("mr-pty-{id}"))
            .spawn(move || {
                let emit_id = id.clone();
                let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                    let mut emit = |event: RunEvent| {
                        if matches!(&event, RunEvent::InteractiveHandoff(_)) {
                            notify::notify(handoff_event.clone());
                        }
                        hub.handle_event(&emit_id, event);
                    };
                    let result = engine::authorize_replay(&mut run, explicit.as_deref(), &mut emit)
                        .and_then(|()| engine::run_interactive(&mut run, &cancel, &terminal, emit))
                        .map(|()| {
                            if terminal.released() {
                                Action::Interactive
                            } else if run.status == Status::AwaitingConfirmation {
                                Action::Confirm
                            } else {
                                Action::Stopped
                            }
                        })
                        .map_err(|e| format!("{e:#}"));
                    (run, result)
                }));
                terminal.finish();
                hub.finish_worker(&id, outcome, |result| {
                    !matches!(result, Ok(Action::Confirm | Action::Interactive))
                });
            })
            .map_err(|e| self.spawn_failed(run_id, e))
            .context("Spawn interactive session thread")?;

        Ok(session)
    }

    /// Discovers runs in `project` whose interactive harness outlived an
    /// earlier `mr` or desktop exit, adopts them, and reconnects their PTYs.
    pub fn adopt_detached(
        self: &Arc<Self>,
        project: &Path,
        cols: u16,
        rows: u16,
        explicit_config: Option<PathBuf>,
    ) -> Vec<String> {
        let Ok(entries) = history::list(project) else {
            return Vec::new();
        };
        let mut adopted = Vec::new();
        for entry in entries {
            let history::Entry::Summary(summary) = entry else {
                continue;
            };
            if summary.status != Status::Running {
                continue;
            }
            if lock(&self.inner)
                .slots
                .get(&summary.id)
                .is_some_and(|s| s.active)
            {
                continue;
            }
            let Ok(run) = engine::load(project, &summary.id) else {
                continue;
            };
            if engine::detached_terminal(&run).is_none() {
                continue;
            }
            let id = run.id.clone();
            self.adopt(run, explicit_config.clone());
            if self
                .start_interactive(&id, cols, rows, explicit_config.clone())
                .is_ok()
            {
                adopted.push(id);
            }
        }
        adopted
    }

    fn handle_event(&self, run_id: &str, event: RunEvent) {
        let outbound = {
            let mut inner = lock(&self.inner);
            let Some(slot) = inner.slots.get_mut(run_id) else {
                return;
            };
            match event {
                RunEvent::State(run) => {
                    slot.run = (*run).clone();
                    Some(SessionEvent::State {
                        run_id: run_id.to_owned(),
                        run,
                    })
                }
                RunEvent::Output(text) => {
                    let lines = slot.push_output(&text);
                    if lines.is_empty() {
                        None
                    } else {
                        Some(SessionEvent::Output {
                            run_id: run_id.to_owned(),
                            lines,
                        })
                    }
                }
                RunEvent::InteractiveHandoff(handoff) => {
                    slot.ready_handoff = Some((*handoff).clone());
                    Some(SessionEvent::InteractiveHandoff {
                        run_id: run_id.to_owned(),
                        handoff,
                    })
                }
            }
        };
        if let Some(event) = outbound {
            self.broadcast(event);
        }
    }

    /// Frees a slot whose worker thread never started.
    fn spawn_failed(&self, run_id: &str, error: std::io::Error) -> std::io::Error {
        let mut inner = lock(&self.inner);
        if let Some(slot) = inner.slots.get_mut(run_id) {
            slot.active = false;
            slot.terminal = None;
        }
        self.idle.notify_all();
        error
    }

    fn finish_worker(
        &self,
        run_id: &str,
        outcome: thread::Result<(Run, std::result::Result<Action, String>)>,
        should_notify: fn(&std::result::Result<Action, String>) -> bool,
    ) {
        let (final_run, result) = match outcome {
            Ok((run, result)) => (Some(Box::new(run)), result),
            Err(payload) => (None, Err(panicked(payload.as_ref()))),
        };
        // Free the slot first: a notification can take a while, and the run
        // may already wait for its terminal to be opened.
        {
            let mut inner = lock(&self.inner);
            if let Some(slot) = inner.slots.get_mut(run_id) {
                slot.active = false;
                slot.terminal = None;
                slot.ready_handoff = None;
                slot.last_outcome = Some(result.clone());
                if let Some(run) = &final_run {
                    slot.run = (**run).clone();
                }
            }
            self.idle.notify_all();
        }
        if let Some(run) = &final_run
            && should_notify(&result)
        {
            notify::notify_outcome(run, &result);
        }
        self.broadcast(SessionEvent::Done {
            run_id: run_id.to_owned(),
            run: final_run,
            outcome: result,
        });
    }

    /// Returns the live [`InteractiveSession`] for `run_id`, if any.
    pub fn terminal(&self, run_id: &str) -> Option<InteractiveSession> {
        lock(&self.inner)
            .slots
            .get(run_id)
            .and_then(|s| s.terminal.clone())
    }

    /// Returns the cancellation handle for `run_id`, if tracked.
    pub fn cancel_handle(&self, run_id: &str) -> Option<Arc<AtomicBool>> {
        lock(&self.inner)
            .slots
            .get(run_id)
            .map(|s| s.cancel.clone())
    }

    /// Requests cancellation of an active run. Returns `true` if active.
    pub fn cancel(&self, run_id: &str) -> bool {
        let inner = lock(&self.inner);
        let Some(slot) = inner.slots.get(run_id) else {
            return false;
        };
        if !slot.active {
            return false;
        }
        slot.cancel.store(true, Ordering::Relaxed);
        true
    }

    /// Stops new workers from starting, for shutdown. Workers already running
    /// keep going until cancelled.
    pub fn close(&self) {
        lock(&self.inner).closed = true;
    }

    /// Requests cancellation of every active run, except interactive
    /// harnesses released to `__pty-host`: cancelling would stop them.
    pub fn cancel_all(&self) {
        let inner = lock(&self.inner);
        for slot in inner.slots.values() {
            if slot.active
                && !slot
                    .terminal
                    .as_ref()
                    .is_some_and(InteractiveSession::released)
            {
                slot.cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Releases a single live interactive harness so it survives in `__pty-host`.
    pub fn release_interactive(&self, run_id: &str) -> bool {
        let terminal = self.terminal(run_id);
        if let Some(session) = terminal
            && session.live()
        {
            session.release();
            return true;
        }
        false
    }

    /// Releases every live interactive harness (so they survive app quit) and
    /// returns their run IDs.
    pub fn release_all_interactive(&self) -> Vec<String> {
        let terminals: Vec<(String, InteractiveSession)> = {
            let inner = lock(&self.inner);
            inner
                .slots
                .iter()
                .filter_map(|(id, slot)| {
                    slot.terminal
                        .as_ref()
                        .filter(|t| t.live())
                        .map(|t| (id.clone(), t.clone()))
                })
                .collect()
        };
        let mut released = Vec::new();
        for (id, session) in terminals {
            session.release();
            released.push(id);
        }
        released
    }

    /// Tells a live interactive harness to finish cleanly using its written
    /// handoff file rather than cancelling.
    pub fn finish_with_handoff(&self, run_id: &str) -> bool {
        if let Some(session) = self.terminal(run_id)
            && session.live()
        {
            session.finish_with_handoff();
            return true;
        }
        false
    }

    /// Returns a snapshot of `run_id`, if loaded.
    pub fn snapshot(&self, run_id: &str) -> Option<RunSnapshot> {
        lock(&self.inner).slots.get(run_id).map(Slot::snapshot)
    }

    /// Returns snapshots of all loaded runs, optionally filtered by `project`.
    pub fn snapshots(&self, project: Option<&Path>) -> Vec<RunSnapshot> {
        let inner = lock(&self.inner);
        inner
            .order
            .iter()
            .filter_map(|id| inner.slots.get(id))
            .filter(|slot| project.is_none_or(|p| slot.run.project == p))
            .map(Slot::snapshot)
            .collect()
    }

    /// Copy only what a project listing needs while holding the worker lock.
    pub fn list_state(&self, project: &Path) -> HashMap<String, RunListState> {
        lock(&self.inner)
            .slots
            .values()
            .filter(|slot| slot.run.project == project)
            .map(|slot| {
                let state = RunListState {
                    run: slot.run.clone(),
                    active: slot.active,
                    interactive_live: slot.terminal.is_some(),
                    has_ready_handoff: slot.ready_handoff.is_some(),
                };
                (slot.run.id.clone(), state)
            })
            .collect()
    }

    /// Count of tracked runs currently awaiting user input or attention.
    pub fn attention_count(&self) -> usize {
        lock(&self.inner)
            .slots
            .values()
            .filter(|slot| {
                matches!(
                    slot.run.status,
                    Status::Interactive
                        | Status::AwaitingConfirmation
                        | Status::Failed
                        | Status::Blocked
                ) || slot.ready_handoff.is_some()
            })
            .count()
    }

    /// Count of currently active worker threads.
    pub fn active_count(&self) -> usize {
        lock(&self.inner)
            .slots
            .values()
            .filter(|slot| slot.active)
            .count()
    }

    /// Count of live interactive harnesses.
    pub fn live_terminal_count(&self) -> usize {
        lock(&self.inner)
            .slots
            .values()
            .filter(|slot| slot.terminal.as_ref().is_some_and(InteractiveSession::live))
            .count()
    }

    /// Blocks up to `timeout` until all worker threads have finished.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut inner = lock(&self.inner);
        while inner.slots.values().any(|s| s.active) {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, wait_res) = self
                .idle
                .wait_timeout(inner, remaining)
                .unwrap_or_else(|e| e.into_inner());
            inner = guard;
            if wait_res.timed_out() {
                return !inner.slots.values().any(|s| s.active);
            }
        }
        true
    }
}

/// Wrapper implementing [`engine::RunHost`] around an `Arc<SessionHub>`.
pub struct HubRunHost(pub Arc<SessionHub>);

impl SessionHub {
    /// Returns an [`engine::RunHost`] adapter suitable for `engine::set_run_host`.
    pub fn as_run_host(self: &Arc<Self>) -> Arc<dyn engine::RunHost> {
        Arc::new(HubRunHost(Arc::clone(self)))
    }
}

impl engine::RunHost for HubRunHost {
    fn drive(&self, project: &Path, id: &str) -> Result<()> {
        let run = engine::load(project, id)?;
        self.0.drive_run(run, None)
    }

    fn retry(&self, project: &Path, id: &str) -> Result<()> {
        let run = engine::command(
            project,
            id,
            None,
            engine::Cmd::Retry {
                interactive: false,
                model: None,
            },
        )?;
        self.0.drive_run(run, None)
    }

    fn cancel(&self, id: &str) -> bool {
        self.0.cancel(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CustomAdapter, Settings, Stage, Workflow};

    /// A run whose only stage uses a `python3` adapter: CI has no real harness.
    fn mock_run(dir: &Path) -> engine::Run {
        let settings = Settings {
            workflows: vec![Workflow::new(
                "W",
                vec![Stage {
                    id: "implement".into(),
                    harness: "mock".into(),
                    ..Stage::default()
                }],
            )],
            adapters: std::collections::BTreeMap::from([(
                "mock".into(),
                CustomAdapter {
                    command: "python3".into(),
                    ..CustomAdapter::default()
                },
            )]),
            ..Settings::default()
        };
        engine::Run::create(
            dir,
            &settings,
            &settings.workflows[0],
            "test task".into(),
            false,
        )
        .unwrap()
    }

    #[test]
    fn hub_tracks_adopted_runs_and_attention_counts() {
        let dir = tempfile::tempdir().unwrap();
        let mut run = mock_run(dir.path());
        let id = run.id.clone();
        let hub = SessionHub::new();
        let rx = hub.subscribe();

        hub.adopt(run.clone(), None);
        assert_eq!(hub.snapshots(None).len(), 1);
        assert_eq!(hub.attention_count(), 0);
        assert!(!hub.cancel(&id));

        run.status = Status::AwaitingConfirmation;
        hub.update_idle(run).unwrap();
        assert_eq!(hub.attention_count(), 1);
        assert!(matches!(
            rx.try_recv().unwrap(),
            SessionEvent::State { run_id, .. } if run_id == id
        ));

        hub.handle_event(&id, RunEvent::Output("retained output".into()));
        hub.handle_event(
            &id,
            RunEvent::InteractiveHandoff(Box::new(Handoff::unstructured("ready".into()))),
        );
        let project = dir.path().canonicalize().unwrap();
        assert!(hub.list_state(&project.join("other")).is_empty());
        let listed = hub.list_state(&project);
        assert_eq!(listed[&id].run.status, Status::AwaitingConfirmation);
        assert!(!listed[&id].active);
        assert!(listed[&id].has_ready_handoff);
        assert_eq!(hub.snapshot(&id).unwrap().logs, ["retained output"]);

        let host = hub.as_run_host();
        assert!(!host.cancel(&id));
    }

    #[test]
    fn closed_hub_starts_no_worker() {
        let dir = tempfile::tempdir().unwrap();
        let mut run = mock_run(dir.path());
        // Complete: if the check regresses, the driver has nothing to launch.
        run.status = Status::Complete;
        let hub = SessionHub::new();
        hub.adopt(run.clone(), None);
        hub.close();

        assert!(hub.drive_run(run, None).is_err());
        assert_eq!(hub.active_count(), 0);
    }
}
