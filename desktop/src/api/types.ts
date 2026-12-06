// Typed DTOs mirroring `desktop-core/src/dto.rs` and `desktop-core/src/pty_bridge.rs`.

export interface RepoInfoDto {
  name: string;
  head: string;
  detached: boolean;
  changes: number;
  status_error?: string | null;
}

export interface TrustReviewDto {
  project: string;
  source: string;
  items: string[];
  text: string;
  digest: string;
}

export interface ProjectInfo {
  path: string;
  name: string;
  repo?: RepoInfoDto | null;
  trusted: boolean;
  /** The project's config has parts that apply only once trusted. */
  needs_trust: boolean;
  trust_review?: TrustReviewDto | null;
  config_source?: string | null;
  save_path: string;
}

/** `attachments::Attachment`: a file, an upload, or a Git repository attached to instructions. */
export type Attachment =
  | { kind: "file"; path: string }
  | { kind: "upload"; name: string; data: string }
  | { kind: "repo"; url: string; rev?: string; path?: string };

/** `attachments::Resolved`: what a run copied when it started. */
export interface ResolvedAttachment {
  stage?: string | null;
  kind: "file" | "upload" | "repo";
  source: string;
  name: string;
  bytes?: number;
  rev?: string;
  commit?: string;
  path?: string;
}

export interface StageConfig {
  id: string;
  name: string;
  role: string;
  harness: string;
  model: string;
  provider?: string | null;
  effort?: string | null;
  mode?: string;
  enabled?: boolean;
  sandbox?: string | null;
  instructions?: string;
  /** Files and Git repositories copied into each run for this stage. */
  attachments?: Attachment[];
  execution?: string | null;
  after?: string[];
  /** `config::FanOut`: several models run the stage; the best result continues. */
  fan_out?: {
    candidates: Array<{
      id?: string | null;
      harness: string;
      model: string;
      provider?: string | null;
    }>;
    judge?: string;
  } | null;
  [key: string]: unknown;
}

export interface WorkflowConfig {
  name: string;
  stages: StageConfig[];
  sandbox_default?: string;
  max_repair_passes?: number;
  [key: string]: unknown;
}

export interface SettingsConfig {
  version: number;
  workflows: WorkflowConfig[];
  [key: string]: unknown;
}

export interface ProjectSettingsDto {
  project: ProjectInfo;
  settings: SettingsConfig;
  raw_workflow_count: number;
}

export interface PreviewDto {
  workflow: string;
  text: string;
}

export interface RunSummary {
  id: string;
  created_at: string;
  updated_at: string;
  status: string;
  workflow: string;
  task: string;
  enabled_stages: number;
  complete_stages: number;
  attempts: number;
  error?: string | null;
  worktree: boolean;
  rerun_of?: string | null;
}

export interface RunListItem {
  summary: RunSummary;
  active: boolean;
  interactive_live: boolean;
  has_detached_terminal: boolean;
  has_ready_handoff: boolean;
}

export interface AttemptDto {
  number: number;
  started_at: string;
  finished_at?: string | null;
  model: string;
  mode: string;
  status: string;
  exit_code?: number | null;
  error?: string | null;
  tree_before?: string | null;
  tree_after?: string | null;
  usage?: {
    input_tokens?: number | null;
    output_tokens?: number | null;
    cache_read_tokens?: number | null;
    cache_write_tokens?: number | null;
  } | null;
}

/** `handoff::Handoff`. */
export interface HandoffDto {
  summary: string;
  verdict?: string;
  findings?: Array<{ severity: string; description: string }>;
  decisions?: string[];
  files_changed?: string[];
  tests?: Array<{ command: string; status: string; required?: boolean }>;
  unresolved?: string[];
  next_steps?: string[];
  selected?: string | null;
  [key: string]: unknown;
}

/** `engine::StageState`; a stage's error is on its last attempt. */
export interface StageStateDto {
  status: string;
  /** Why an enabled stage was skipped (`when_changed`). */
  skipped_reason?: string | null;
  /** A forked run reused this stage's result from the run it forked. */
  inherited?: string | null;
  attempts: AttemptDto[];
  handoff?: HandoffDto | null;
  fan_out?: {
    candidates: Array<{
      id: string;
      harness: string;
      model: string;
      status: string;
    }>;
    selection?: { candidate: string; by: string; reason: string } | null;
  } | null;
}

export interface RunDto {
  id: string;
  project: string;
  workspace: string;
  task: string;
  status: string;
  cursor: number;
  created_at: string;
  updated_at: string;
  workflow: WorkflowConfig;
  stages: StageStateDto[];
  attachments?: ResolvedAttachment[];
  error?: string | null;
  [key: string]: unknown;
}

export type RunOutcomeDto =
  | { kind: "complete" }
  | { kind: "interactive" }
  | { kind: "confirm" }
  | { kind: "stopped" }
  | { kind: "error"; message: string };

export interface CostSummaryDto {
  tokens: number;
  usd?: number | null;
  text: string;
  short: string;
}

/** `ship::Outcome`. */
export interface ShipOutcomeDto {
  run: string;
  branch: string;
  commit?: string | null;
  author?: string | null;
  /** "remote/branch" once pushed. */
  pushed?: string | null;
  pr_url?: string | null;
  files: string[];
  error?: string | null;
}

export interface RunDetailDto {
  run: RunDto;
  active: boolean;
  interactive_live: boolean;
  has_detached_terminal: boolean;
  ready_handoff?: HandoffDto | null;
  logs: string[];
  last_outcome?: RunOutcomeDto | null;
  cost_summary: CostSummaryDto;
  ship_outcomes: ShipOutcomeDto[];
  repair_blocked: boolean;
  has_session: boolean;
}

/** `dto::RunActivityDto`: the run as saved (status and last save, as `RunDto` has them) and its attempts. */
export interface RunActivityDto {
  status: string;
  updated_at: string;
  attempts: ActivityAttemptDto[];
}

/** `dto::ActivityAttemptDto`: one stage or fan-out candidate attempt's output. */
export interface ActivityAttemptDto {
  stage: number;
  candidate?: string | null;
  number: number;
  harness: string;
  model: string;
  status: string;
  started_at: string;
  finished_at?: string | null;
  usage?: AttemptDto["usage"];
  /** How the event lines were formatted (`OutputKind::name`); `text` is plain terminal text with no tool events. */
  format: string;
  /** The provider the attempt's model ran on, if the config named one. */
  provider?: string | null;
  /**
   * stdout.log's display lines, one entry per harness event; `offset` is its
   * byte offset in the file, which names it across reads; `plain` when it
   * passed through as plain text, not a harness event. Null when stdout.log
   * couldn't be read.
   */
  events?: Array<{ offset: number; plain: boolean; lines: string[] }> | null;
  /** The summary of the handoff the attempt produced (its handoff.json); for a ship attempt, what it shipped or previewed. */
  handoff?: string | null;
  /** A checks-only stage: no harness ran, and the router wrote its handoff from the checks, after them. */
  checks_only: boolean;
  checks: Array<{ command: string; status: "passed" | "failed" | "not_run"; outcome: string }>;
}

export interface DiffFileDto {
  status: string;
  path: string;
}

export interface RunDiffDto {
  run_id: string;
  from_tree?: string | null;
  to_tree?: string | null;
  files: DiffFileDto[];
  patch: string;
  note?: string | null;
}

export interface StageHandoffDto {
  stage_id: string;
  stage_name: string;
  role: string;
  handoff?: HandoffDto | null;
}

export interface ApplyPlanDto {
  run_id: string;
  digest: string;
  preview: string;
  files: string[];
}

export interface ApplyResultDto {
  run_id: string;
  applied_files: number;
  check_only: boolean;
  summary: string;
}

export interface ShipPlanDto {
  run_id: string;
  digest: string;
  preview: string;
  branch: string;
  base: string;
  commit_message: string;
  files: string[];
  push: boolean;
  push_remote?: string | null;
  warnings: string[];
  pull_request: boolean;
  flagged_git_config: string[];
  plan_dir: string;
  patch: string;
  /** A ship stage's plan: confirm with `shipConfirmStage`, not `shipApply`. */
  stage_confirmation: boolean;
}

export interface DoctorReportDto {
  harness: string;
  builtin: boolean;
  program: string;
  path?: string | null;
  version?: string | null;
  tested_versions: string[];
  version_tested?: boolean | null;
  version_pin?: string | null;
  version_pin_ok?: boolean | null;
  /** `doctor::AuthHint`: env var names or config paths, never values. */
  auth_hint?: {
    status: "ready" | "missing";
    signals: string[];
    detail: string;
  } | null;
}

export interface DoctorBundleDto {
  reports: DoctorReportDto[];
  sandbox_line: string;
  tools_line: string;
  providers_line?: string | null;
  pins_line?: string | null;
  auth_hints_line?: string | null;
}

export interface CatalogModelDto {
  id: string;
  provider: string;
  label: string;
  source: string;
  availability: string;
  efforts: string[];
  default_effort: string;
}

export interface CatalogDto {
  harness: string;
  models: CatalogModelDto[];
  note: string;
  efforts: string[];
  effort_source: string;
}

export interface StatsRowDto {
  role: string;
  harness: string;
  model: string;
  runs: number;
  success_rate: number;
  mean_retries: number;
  repair_rate: number;
  median_ms?: number | null;
  mean_usd?: number | null;
}

export interface StatsDto {
  project: string;
  table: string;
  rows: StatsRowDto[];
}

export interface ScheduleDto {
  id: string;
  workflow: string;
  task: string;
  trigger: string;
  enabled: boolean;
  approved: boolean;
  digest?: string | null;
  next_due?: string | null;
  last_run?: string | null;
}

export interface ShellEnvStatus {
  state: string;
  shell?: string | null;
  path_entries: string[];
  from_cache: boolean;
  updated_at?: string | null;
  note?: string | null;
}

export interface QuitStatusDto {
  active_runs: number;
  live_terminals: number;
  attention_count: number;
}

export type RunStreamFrame =
  | { type: "state"; run_id: string; status: string; attention_count: number; run: RunDto }
  | { type: "output"; run_id: string; lines: string[] }
  | { type: "interactive_handoff"; run_id: string; handoff: HandoffDto; attention_count: number }
  | { type: "terminal_ready"; run_id: string }
  | { type: "done"; run_id: string; outcome: RunOutcomeDto; attention_count: number };

export type TerminalFrame =
  | { type: "snapshot"; seq: number; cols: number; rows: number; data_b64: string; history_b64?: string }
  | { type: "data"; seq: number; data_b64: string }
  | { type: "exit"; run_id: string }
  | { type: "error"; message: string };

/** `updater::UpdateStatus` (src-tauri/src/updater.rs). */
export type UpdatePhase =
  | { phase: "unsupported"; reason: string }
  | { phase: "idle" }
  | { phase: "checking"; manual: boolean }
  | { phase: "up_to_date"; manual: boolean }
  | { phase: "downloading"; version: string; percent: number | null }
  | { phase: "ready"; version: string }
  /** `version`: the release that failed to download, verify, or install; null when the feed couldn't be read. */
  | { phase: "error"; manual: boolean; version: string | null; message: string };

export type UpdateStatus = UpdatePhase & { current_version: string };

/** Native menu items the frontend handles (src-tauri `with_app_menu`). */
export type MenuAction = "settings" | "toggle-sidebar" | "updates";
