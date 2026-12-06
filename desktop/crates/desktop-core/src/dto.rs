//! Serializable DTOs shared across Tauri IPC (`src-tauri`) and the loopback
//! HTTP/SSE/WebSocket dev transport (`dev_server`).

use model_router::{
    catalog::{Catalog, Model as CatalogModel},
    config::{Settings, Workflow},
    doctor::Report as DoctorReport,
    engine::Run,
    handoff::Handoff,
    history::RunSummary,
    ship,
    storage::RepoInfo,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Serializable Git repository info for the sidebar/header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoInfoDto {
    pub name: String,
    pub head: String,
    pub detached: bool,
    pub changes: usize,
    pub status_error: Option<String>,
}

impl From<RepoInfo> for RepoInfoDto {
    fn from(r: RepoInfo) -> Self {
        Self {
            name: r.name,
            head: r.head,
            detached: r.detached,
            changes: r.changes,
            status_error: r.status_error,
        }
    }
}

/// Summary of a project shown in the desktop sidebar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub path: String,
    pub name: String,
    pub repo: Option<RepoInfoDto>,
    pub trusted: bool,
    /// The project's config has parts that apply only once trusted.
    pub needs_trust: bool,
    pub trust_review: Option<TrustReviewDto>,
    pub config_source: Option<String>,
    pub save_path: String,
}

/// Review payload shown in the mandatory Project Trust modal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustReviewDto {
    pub project: String,
    pub source: String,
    pub items: Vec<String>,
    pub text: String,
    pub digest: String,
}

/// Settings + trust state for an opened project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSettingsDto {
    pub project: ProjectInfo,
    pub settings: Settings,
    pub raw_workflow_count: usize,
}

/// Dry-run preview result (exact redacted argv/env/sandbox/policy text).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewDto {
    pub workflow: String,
    pub text: String,
}

/// Combined live + historical run item for the Runs list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunListItem {
    pub summary: RunSummary,
    pub active: bool,
    pub interactive_live: bool,
    pub has_detached_terminal: bool,
    pub has_ready_handoff: bool,
}

/// One stage or fan-out candidate attempt's output, for the Activity graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityAttemptDto {
    /// Index into the run's workflow stages.
    pub stage: usize,
    /// The fan-out candidate's ID; None for the stage's own attempt.
    pub candidate: Option<String>,
    /// The engine's 1-based attempt number.
    pub number: usize,
    pub harness: String,
    pub model: String,
    pub status: model_router::engine::Status,
    /// RFC 3339.
    pub started_at: String,
    pub finished_at: Option<String>,
    pub usage: Option<model_router::handoff::Usage>,
    /// How `lines` were formatted: `OutputKind::name`, `text` for plain
    /// terminal text (an interactive attempt or a text harness).
    pub format: String,
    /// The provider the attempt's model ran on, if the config named one.
    pub provider: Option<String>,
    /// stdout.log as display lines, one entry per harness event
    /// (`events::saved_events`); None when it couldn't be read.
    pub events: Option<Vec<ActivityEventDto>>,
    /// The summary of the handoff the attempt produced (its handoff.json);
    /// for a ship attempt, what it shipped or previewed. None when it left
    /// none.
    pub handoff: Option<String>,
    /// A checks-only stage: no harness ran, and the router wrote its handoff
    /// from the checks, after them.
    pub checks_only: bool,
    /// The router's checks after the harness, in order.
    pub checks: Vec<ActivityCheckDto>,
}

/// What `get_run_activity` returns: the run as saved, and its attempts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunActivityDto {
    /// The saved run's status and last save, as the run detail has them: a
    /// view showing an older detail (another process moved the run on)
    /// refreshes it, and stops polling once the run ends.
    pub status: model_router::engine::Status,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub attempts: Vec<ActivityAttemptDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityEventDto {
    /// Byte offset in stdout.log of the line it came from: names the event
    /// across reads, as the file grows and its head leaves the tail read.
    pub offset: u64,
    /// It passed through as plain text (`events::SavedEvent::plain`): not a
    /// tool call or result, whatever it looks like.
    pub plain: bool,
    /// Its display lines; a message's later lines are indented.
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityCheckDto {
    /// Shell-quoted, as the check log shows it.
    pub command: String,
    pub status: model_router::handoff::TestStatus,
    pub outcome: String,
}

/// Full run detail returned to the Run Monitor view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDetailDto {
    pub run: Run,
    pub active: bool,
    pub interactive_live: bool,
    pub has_detached_terminal: bool,
    pub ready_handoff: Option<Handoff>,
    pub logs: Vec<String>,
    pub last_outcome: Option<RunOutcomeDto>,
    pub cost_summary: CostSummaryDto,
    pub ship_outcomes: Vec<ship::Outcome>,
    /// Stopped by its review's repair limit: `allow_repair` applies.
    pub repair_blocked: bool,
    /// The current stage runs one harness session: retrying it in a terminal
    /// and taking it over apply (not fan-out, checks-only, or ship stages).
    pub has_session: bool,
}

/// Serializable run driver outcome.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunOutcomeDto {
    Complete,
    Interactive,
    Confirm,
    Stopped,
    Error { message: String },
}

/// Estimated token/USD cost summary for a run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CostSummaryDto {
    pub tokens: u64,
    pub usd: Option<f64>,
    pub text: String,
    pub short: String,
}

/// Diff payload for a run (or specific stage) from sanitized Git snapshots.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDiffDto {
    pub run_id: String,
    pub from_tree: Option<String>,
    pub to_tree: Option<String>,
    pub files: Vec<DiffFileDto>,
    pub patch: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffFileDto {
    pub status: String,
    pub path: String,
}

/// Collected handoffs across stages of a run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageHandoffDto {
    pub stage_id: String,
    pub stage_name: String,
    pub role: String,
    pub handoff: Option<Handoff>,
}

/// Worktree apply plan preview.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyPlanDto {
    pub run_id: String,
    /// Binds Apply to this preview: a changed plan is refused.
    pub digest: String,
    pub preview: String,
    pub files: Vec<String>,
}

/// Worktree apply execution result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyResultDto {
    pub run_id: String,
    pub applied_files: usize,
    pub check_only: bool,
    pub summary: String,
}

/// Ship preview payload rendered in the mandatory Ship Confirmation modal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShipPlanDto {
    pub run_id: String,
    pub digest: String,
    pub preview: String,
    pub branch: String,
    pub base: String,
    pub commit_message: String,
    pub files: Vec<String>,
    pub push: bool,
    /// The remote pushed to, when pushing.
    pub push_remote: Option<String>,
    pub warnings: Vec<String>,
    pub pull_request: bool,
    pub flagged_git_config: Vec<String>,
    pub plan_dir: PathBuf,
    pub patch: String,
    /// The plan of a ship stage awaiting confirmation: confirm it with
    /// `ship_confirm_stage` and this digest, not `ship_apply`.
    pub stage_confirmation: bool,
}

/// Harnesses / doctor / sandbox / provider diagnostic bundle.
#[derive(Debug, Clone, Serialize)]
pub struct DoctorBundleDto {
    pub reports: Vec<DoctorReport>,
    pub sandbox_line: String,
    pub tools_line: String,
    pub providers_line: Option<String>,
    pub pins_line: Option<String>,
    pub auth_hints_line: Option<String>,
}

/// Model catalog response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogDto {
    pub harness: String,
    pub models: Vec<CatalogModel>,
    pub note: String,
    pub efforts: Vec<String>,
    pub effort_source: String,
}

impl CatalogDto {
    pub fn from_catalog(harness: String, catalog: Catalog) -> Self {
        Self {
            harness,
            models: catalog.models,
            note: catalog.note,
            efforts: catalog.efforts,
            effort_source: catalog.effort_source,
        }
    }
}

/// Aggregated routing statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsDto {
    pub project: String,
    pub table: String,
    pub rows: Vec<StatsRowDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsRowDto {
    pub role: String,
    pub harness: String,
    pub model: String,
    pub runs: usize,
    pub success_rate: f64,
    pub mean_retries: f64,
    pub repair_rate: f64,
    pub median_ms: Option<i64>,
    pub mean_usd: Option<f64>,
}

/// Project schedule list item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleDto {
    pub id: String,
    pub workflow: String,
    pub task: String,
    pub trigger: String,
    pub enabled: bool,
    pub approved: bool,
    /// What approval binds to; approving with a stale digest is refused.
    pub digest: Option<String>,
    pub next_due: Option<String>,
    pub last_run: Option<String>,
}

/// Streaming run event pushed to frontends over Tauri Channel or SSE.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunStreamFrame {
    State {
        run_id: String,
        status: String,
        attention_count: usize,
        run: Box<Run>,
    },
    Output {
        run_id: String,
        lines: Vec<String>,
    },
    InteractiveHandoff {
        run_id: String,
        handoff: Box<Handoff>,
        attention_count: usize,
    },
    TerminalReady {
        run_id: String,
    },
    Done {
        run_id: String,
        outcome: RunOutcomeDto,
        attention_count: usize,
    },
}

/// Start-run request payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartRunRequest {
    pub project: String,
    pub workflow: String,
    pub task: String,
    #[serde(default)]
    pub worktree: bool,
    /// Files, uploads, and Git repositories attached to the task.
    #[serde(default)]
    pub attachments: Vec<model_router::attachments::Attachment>,
}

/// Retry-stage request payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryStageRequest {
    pub project: String,
    pub run_id: String,
    #[serde(default)]
    pub interactive: bool,
    pub model: Option<String>,
}

/// Fork-run request payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForkRunRequest {
    pub project: String,
    pub run_id: String,
    pub stage_id: String,
    pub model: Option<String>,
}

/// Save-workflow request payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveWorkflowRequest {
    pub project: String,
    pub workflow: Workflow,
}

/// Quit status reported before closing the desktop app.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuitStatusDto {
    pub active_runs: usize,
    pub live_terminals: usize,
    pub attention_count: usize,
}
