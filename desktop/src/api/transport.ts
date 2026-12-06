// Unified transport seam: uses Tauri v2 IPC (`invoke` + `Channel`) inside the
// native desktop bundle, and transparently falls back to `desktop-dev-server`
// HTTP + SSE + WebSocket when running in a browser for dev or automated QA.

import { Channel, invoke } from "@tauri-apps/api/core";
import { createDemoTransport } from "./demoTransport";
import type {
  Attachment,
  RunActivityDto,
  ApplyPlanDto,
  ApplyResultDto,
  CatalogDto,
  DoctorBundleDto,
  PreviewDto,
  ProjectInfo,
  ProjectSettingsDto,
  QuitStatusDto,
  RunDetailDto,
  RunDiffDto,
  RunListItem,
  RunStreamFrame,
  ScheduleDto,
  ShellEnvStatus,
  ShipOutcomeDto,
  ShipPlanDto,
  StageHandoffDto,
  StatsDto,
  TerminalFrame,
  TrustReviewDto,
  UpdateStatus,
  MenuAction,
  WorkflowConfig,
} from "./types";

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in window &&
    Boolean((window as unknown as Record<string, unknown>).__TAURI_INTERNALS__)
  );
}

function encodeBytesBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

export function decodeBase64Bytes(b64: string): Uint8Array {
  const raw = atob(b64);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i += 1) {
    out[i] = raw.charCodeAt(i);
  }
  return out;
}

export function encodeStringBase64(text: string): string {
  return encodeBytesBase64(new TextEncoder().encode(text));
}

export function encodeBinaryStringBase64(binary: string): string {
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i) & 0xff;
  }
  return encodeBytesBase64(bytes);
}

/**
 * The dev server's per-launch token. It prints `…/#token=<token>`; the first
 * load keeps it for this tab and removes it from the address bar.
 */
function devToken(): string {
  const fromHash = new URLSearchParams(window.location.hash.slice(1)).get("token");
  if (fromHash) {
    sessionStorage.setItem("mr-dev-token", fromHash);
    history.replaceState(null, "", window.location.pathname + window.location.search);
  }
  return sessionStorage.getItem("mr-dev-token") ?? "";
}

function authHeaders(): Record<string, string> {
  return { Authorization: `Bearer ${devToken()}` };
}

async function httpCmd<T>(cmd: string, payload: Record<string, unknown> = {}): Promise<T> {
  const resp = await fetch(`/api/cmd/${cmd}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...authHeaders() },
    body: JSON.stringify(payload),
  });
  if (resp.status === 401) {
    throw new Error("Not authorized: open the URL desktop-dev-server printed (it carries the access token).");
  }
  const data = (await resp.json()) as T & { error?: string };
  if (!resp.ok) {
    throw new Error(data.error ?? `Request failed (${resp.status})`);
  }
  return data;
}

/**
 * A terminal attachment. The transport acknowledges each snapshot and data
 * frame once `onFrame` returns, including frames that arrive before
 * `attachPty` resolves.
 */
async function httpPost<T>(path: string): Promise<T> {
  const resp = await fetch(path, { method: "POST", headers: authHeaders() });
  const data = (await resp.json()) as T & { error?: string };
  if (!resp.ok) throw new Error(data.error ?? `Request failed (${resp.status})`);
  return data;
}

export interface PtyConnection {
  writeUtf8(text: string): void;
  writeBinary(binary: string): void;
  resize(cols: number, rows: number): void;
  /** Resolves false when nothing was released (the harness hasn't started). */
  detach(releaseHost: boolean): Promise<boolean>;
  finishWithHandoff(): void;
}

export interface DesktopTransport {
  health(): Promise<{ ok: boolean; default_project?: string; version?: string }>;
  listRecentProjects(): Promise<ProjectInfo[]>;
  openProject(project: string): Promise<ProjectSettingsDto>;
  pickFolder(): Promise<string | null>;
  /** Absolute paths of files the user picked, or null where there is no native dialog. */
  pickFiles(): Promise<string[] | null>;
  trustReview(project: string): Promise<TrustReviewDto | null>;
  trustApprove(project: string, digest: string): Promise<ProjectSettingsDto>;
  trustRevoke(project: string): Promise<ProjectSettingsDto>;
  saveWorkflow(project: string, workflow: WorkflowConfig): Promise<ProjectSettingsDto>;
  previewRun(project: string, workflow: string, task: string): Promise<PreviewDto>;
  listRuns(project: string): Promise<RunListItem[]>;
  getRun(project: string, runId: string): Promise<RunDetailDto>;
  startRun(req: {
    project: string;
    workflow: string;
    task: string;
    worktree: boolean;
    attachments: Attachment[];
  }): Promise<RunDetailDto>;
  adoptDetached(project: string, cols: number, rows: number): Promise<string[]>;
  cancelRun(runId: string): Promise<boolean>;
  confirmStage(project: string, runId: string): Promise<RunDetailDto>;
  retryStage(req: { project: string; run_id: string; interactive?: boolean; model?: string | null }): Promise<RunDetailDto>;
  retryCandidate(project: string, runId: string, stageId: string, candidateId: string): Promise<RunDetailDto>;
  takeOver(project: string, runId: string): Promise<RunDetailDto>;
  allowRepair(project: string, runId: string): Promise<RunDetailDto>;
  editHandoff(project: string, runId: string, summary: string): Promise<RunDetailDto>;
  forkRun(req: { project: string; run_id: string; stage_id: string; model?: string | null }): Promise<RunDetailDto>;
  getRunDiff(project: string, runId: string, stageId?: string | null): Promise<RunDiffDto>;
  /** Every stage and fan-out candidate attempt's output, in the order they started. */
  getRunActivity(project: string, runId: string): Promise<RunActivityDto>;
  getHandoffs(project: string, runId: string): Promise<StageHandoffDto[]>;
  applyWorktreePlan(project: string, runId: string): Promise<ApplyPlanDto>;
  applyWorktree(
    project: string,
    runId: string,
    checkOnly: boolean,
    approvedDigest: string,
  ): Promise<ApplyResultDto>;
  shipPlan(project: string, runId: string): Promise<ShipPlanDto>;
  shipConfirmStage(project: string, runId: string, approvedDigest: string): Promise<RunDetailDto>;
  shipApply(
    project: string,
    runId: string,
    approvedDigest: string,
    onLog?: (line: string) => void,
  ): Promise<ShipOutcomeDto>;
  doctor(project: string): Promise<DoctorBundleDto>;
  refreshCatalog(project: string, harness: string): Promise<CatalogDto>;
  getStats(project: string, allProjects: boolean): Promise<StatsDto>;
  listSchedules(project: string): Promise<ScheduleDto[]>;
  approveSchedule(project: string, scheduleId: string, digest: string): Promise<ScheduleDto>;
  shellEnvStatus(): Promise<ShellEnvStatus>;
  refreshShellEnv(): Promise<ShellEnvStatus>;
  quitStatus(): Promise<QuitStatusDto>;
  confirmShutdown(leaveInteractiveRunning: boolean): Promise<string[]>;
  setBadgeCount(count: number | null): Promise<void>;
  /** Opens an http(s) link in the default browser, outside the app. */
  openExternal(url: string): void;
  subscribeEvents(onFrame: (frame: RunStreamFrame) => void): () => void;
  /** The native window's close button, with runs or terminals live. */
  onQuitRequested(handler: () => void): () => void;
  updateStatus(): Promise<UpdateStatus>;
  /** A manual check; the result arrives through `onUpdateStatus`. */
  checkForUpdates(): Promise<void>;
  /** Stops runs as quitting does, then relaunches into the installed update. */
  restartToUpdate(leaveInteractiveRunning: boolean): Promise<void>;
  onUpdateStatus(handler: (status: UpdateStatus) => void): () => void;
  /** Native menu items (macOS app and View menus). */
  onMenu(handler: (action: MenuAction) => void): () => void;
  attachPty(
    project: string,
    runId: string,
    cols: number,
    rows: number,
    onFrame: (frame: TerminalFrame) => void,
  ): Promise<PtyConnection>;
}

/** Listens to a Tauri event until the returned function is called. */
function listenTauri<T>(event: string, handler: (payload: T) => void): () => void {
  let unlisten: (() => void) | null = null;
  let disposed = false;
  void import("@tauri-apps/api/event").then(({ listen }) =>
    listen<T>(event, (e) => handler(e.payload)).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    }),
  );
  return () => {
    disposed = true;
    unlisten?.();
  };
}

function createTauriTransport(): DesktopTransport {
  return {
    async health() {
      return { ok: true };
    },
    listRecentProjects: () => invoke("list_recent_projects"),
    openProject: (project) => invoke("open_project", { project }),
    async pickFolder() {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({ directory: true, multiple: false, title: "Open Project Folder" });
      return typeof selected === "string" ? selected : null;
    },
    async pickFiles() {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({ directory: false, multiple: true, title: "Attach Files" });
      return Array.isArray(selected) ? selected : typeof selected === "string" ? [selected] : [];
    },
    trustReview: (project) => invoke("trust_review", { project }),
    trustApprove: (project, digest) => invoke("trust_approve", { project, digest }),
    trustRevoke: (project) => invoke("trust_revoke", { project }),
    saveWorkflow: (project, workflow) => invoke("save_workflow", { req: { project, workflow } }),
    previewRun: (project, workflow, task) => invoke("preview_run", { project, workflow, task }),
    listRuns: (project) => invoke("list_runs", { project }),
    getRun: (project, runId) => invoke("get_run", { project, runId }),
    startRun: (req) => invoke("start_run", { req }),
    adoptDetached: (project, cols, rows) => invoke("adopt_detached", { project, cols, rows }),
    cancelRun: (runId) => invoke("cancel_run", { runId }),
    confirmStage: (project, runId) => invoke("confirm_stage", { project, runId }),
    retryStage: (req) => invoke("retry_stage", { req }),
    retryCandidate: (project, runId, stageId, candidateId) =>
      invoke("retry_candidate", { project, runId, stageId, candidateId }),
    takeOver: (project, runId) => invoke("take_over", { project, runId }),
    allowRepair: (project, runId) => invoke("allow_repair", { project, runId }),
    editHandoff: (project, runId, summary) => invoke("edit_handoff", { project, runId, summary }),
    forkRun: (req) => invoke("fork_run", { req }),
    getRunDiff: (project, runId, stageId) =>
      invoke("get_run_diff", { project, runId, stageId: stageId ?? null }),
    getRunActivity: (project, runId) => invoke("get_run_activity", { project, runId }),
    getHandoffs: (project, runId) => invoke("get_handoffs", { project, runId }),
    applyWorktreePlan: (project, runId) => invoke("apply_worktree_plan", { project, runId }),
    applyWorktree: (project, runId, checkOnly, approvedDigest) =>
      invoke("apply_worktree", { project, runId, checkOnly, approvedDigest }),
    shipPlan: (project, runId) => invoke("ship_plan", { project, runId }),
    shipConfirmStage: (project, runId, approvedDigest) =>
      invoke("ship_confirm_stage", { project, runId, approvedDigest }),
    shipApply(project, runId, approvedDigest, onLog) {
      const channel = new Channel<string>();
      if (onLog) channel.onmessage = onLog;
      return invoke("ship_apply", { project, runId, approvedDigest, onLog: channel });
    },
    doctor: (project) => invoke("doctor", { project }),
    refreshCatalog: (project, harness) => invoke("refresh_catalog", { project, harness }),
    getStats: (project, allProjects) => invoke("get_stats", { project, allProjects }),
    listSchedules: (project) => invoke("list_schedules", { project }),
    approveSchedule: (project, scheduleId, digest) =>
      invoke("approve_schedule", { project, scheduleId, digest }),
    shellEnvStatus: () => invoke("shell_env_status"),
    refreshShellEnv: () => invoke("refresh_shell_env"),
    quitStatus: () => invoke("quit_status"),
    confirmShutdown: (leaveInteractiveRunning) =>
      invoke("confirm_shutdown", { leaveInteractiveRunning }),
    setBadgeCount: (count) => invoke("set_badge_count", { count }),
    // The webview drops `window.open`.
    openExternal: (url) => void invoke("open_external_url", { url }).catch(() => {}),
    subscribeEvents(onFrame) {
      let active = true;
      const channel = new Channel<RunStreamFrame>();
      channel.onmessage = (msg) => {
        if (active) onFrame(msg);
      };
      void invoke("subscribe_events", { channel });
      return () => {
        active = false;
      };
    },
    onQuitRequested: (handler) => listenTauri("quit-requested", handler),
    updateStatus: () => invoke("update_status"),
    checkForUpdates: () => invoke("check_for_updates"),
    restartToUpdate: (leaveInteractiveRunning) => invoke("restart_to_update", { leaveInteractiveRunning }),
    onUpdateStatus: (handler) => listenTauri("update-status", handler),
    onMenu: (handler) => listenTauri("menu", handler),
    async attachPty(project, runId, cols, rows, onFrame) {
      // The first snapshot can arrive before `pty_attach` returns the attach
      // id; hold its ack until then, or the pump waits for credit forever.
      let attachId: number | null = null;
      let pendingAck = 0;
      const ack = (seq: number) => {
        if (attachId === null) pendingAck = Math.max(pendingAck, seq);
        else void invoke("pty_ack", { runId, attachId, seq });
      };
      const channel = new Channel<TerminalFrame>();
      channel.onmessage = (frame) => {
        onFrame(frame);
        if (frame.type === "snapshot" || frame.type === "data") ack(frame.seq);
      };
      attachId = await invoke<number>("pty_attach", { project, runId, cols, rows, channel });
      if (pendingAck) ack(pendingAck);
      const id = attachId;
      // `pty_write` runs off the main thread and may wait on a large paste:
      // send one write at a time so keystrokes keep their order.
      let writes = Promise.resolve();
      const write = (dataB64: string) => {
        writes = writes
          .then(() => invoke("pty_write", { runId, attachId: id, dataB64 }))
          .then(
            () => undefined,
            () => undefined,
          );
      };
      return {
        writeUtf8: (text) => write(encodeStringBase64(text)),
        writeBinary: (binary) => write(encodeBinaryStringBase64(binary)),
        resize: (c, r) => {
          void invoke("pty_resize", { runId, attachId: id, cols: c, rows: r });
        },
        detach: (releaseHost) =>
          invoke<boolean>("pty_detach", { runId, attachId: id, releaseHost }).catch(() => false),
        finishWithHandoff: () => {
          void invoke("pty_finish_with_handoff", { runId });
        },
      };
    },
  };
}

function createHttpTransport(): DesktopTransport {
  return {
    async health() {
      const resp = await fetch("/api/health", { headers: authHeaders() });
      if (resp.status === 401) {
        throw new Error("Not authorized: open the URL desktop-dev-server printed (it carries the access token).");
      }
      return (await resp.json()) as { ok: boolean; default_project?: string; version?: string };
    },
    listRecentProjects: () => httpCmd("list_recent_projects"),
    openProject: (project) => httpCmd("open_project", { project }),
    async pickFolder() {
      return window.prompt("Enter absolute project directory path:");
    },
    async pickFiles() {
      return null;
    },
    trustReview: (project) => httpCmd("trust_review", { project }),
    trustApprove: (project, digest) => httpCmd("trust_approve", { project, digest }),
    trustRevoke: (project) => httpCmd("trust_revoke", { project }),
    saveWorkflow: (project, workflow) => httpCmd("save_workflow", { project, workflow }),
    previewRun: (project, workflow, task) => httpCmd("preview_run", { project, workflow, task }),
    listRuns: (project) => httpCmd("list_runs", { project }),
    getRun: (project, runId) => httpCmd("get_run", { project, run_id: runId }),
    startRun: (req) => httpCmd("start_run", req),
    adoptDetached: (project, cols, rows) => httpCmd("adopt_detached", { project, cols, rows }),
    async cancelRun(runId) {
      const res = await httpCmd<{ cancelled: boolean }>("cancel_run", { run_id: runId });
      return res.cancelled;
    },
    confirmStage: (project, runId) => httpCmd("confirm_stage", { project, run_id: runId }),
    retryStage: (req) => httpCmd("retry_stage", req),
    retryCandidate: (project, runId, stageId, candidateId) =>
      httpCmd("retry_candidate", {
        project,
        run_id: runId,
        stage_id: stageId,
        candidate_id: candidateId,
      }),
    takeOver: (project, runId) => httpCmd("take_over", { project, run_id: runId }),
    allowRepair: (project, runId) => httpCmd("allow_repair", { project, run_id: runId }),
    editHandoff: (project, runId, summary) =>
      httpCmd("edit_handoff", { project, run_id: runId, summary }),
    forkRun: (req) => httpCmd("fork_run", req),
    getRunDiff: (project, runId, stageId) =>
      httpCmd("get_run_diff", { project, run_id: runId, stage_id: stageId ?? null }),
    getRunActivity: (project, runId) => httpCmd("get_run_activity", { project, run_id: runId }),
    getHandoffs: (project, runId) => httpCmd("get_handoffs", { project, run_id: runId }),
    applyWorktreePlan: (project, runId) =>
      httpCmd("apply_worktree_plan", { project, run_id: runId }),
    applyWorktree: (project, runId, checkOnly, approvedDigest) =>
      httpCmd("apply_worktree", {
        project,
        run_id: runId,
        check_only: checkOnly,
        approved_digest: approvedDigest,
      }),
    shipPlan: (project, runId) => httpCmd("ship_plan", { project, run_id: runId }),
    shipConfirmStage: (project, runId, approvedDigest) =>
      httpCmd("ship_confirm_stage", { project, run_id: runId, approved_digest: approvedDigest }),
    async shipApply(project, runId, approvedDigest, onLog) {
      const res = await httpCmd<{ outcome: ShipOutcomeDto; logs: string[] }>("ship_apply", {
        project,
        run_id: runId,
        approved_digest: approvedDigest,
      });
      if (onLog) {
        for (const line of res.logs) onLog(line);
      }
      return res.outcome;
    },
    doctor: (project) => httpCmd("doctor", { project }),
    refreshCatalog: (project, harness) => httpCmd("refresh_catalog", { project, harness }),
    getStats: (project, allProjects) =>
      httpCmd("get_stats", { project, all_projects: allProjects }),
    listSchedules: (project) => httpCmd("list_schedules", { project }),
    approveSchedule: (project, scheduleId, digest) =>
      httpCmd("approve_schedule", { project, schedule_id: scheduleId, digest }),
    shellEnvStatus: () => httpCmd("shell_env_status"),
    refreshShellEnv: () => httpCmd("refresh_shell_env"),
    quitStatus: () => httpCmd("quit_status"),
    async confirmShutdown() {
      return [];
    },
    async setBadgeCount() {},
    openExternal: (url) => void window.open(url, "_blank", "noopener,noreferrer"),
    subscribeEvents(onFrame) {
      // EventSource cannot send headers; the token goes in the query.
      const es = new EventSource(`/api/events?${new URLSearchParams({ token: devToken() })}`);
      es.onmessage = (ev) => {
        try {
          onFrame(JSON.parse(ev.data) as RunStreamFrame);
        } catch {}
      };
      return () => es.close();
    },
    onQuitRequested() {
      return () => {};
    },
    async updateStatus() {
      const { version } = await this.health();
      return {
        current_version: version ?? "dev",
        phase: "unsupported",
        reason: "The browser preview doesn't update itself; the installed app checks for updates.",
      };
    },
    async checkForUpdates() {},
    async restartToUpdate() {},
    onUpdateStatus() {
      return () => {};
    },
    onMenu() {
      return () => {};
    },
    async attachPty(project, runId, cols, rows, onFrame) {
      // WebSockets cannot send headers either: a single-use ticket bought
      // with the token authorizes the upgrade.
      const { ticket } = await httpPost<{ ticket: string }>("/api/ws-ticket");
      const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
      const params = new URLSearchParams({
        project,
        cols: String(cols),
        rows: String(rows),
        ticket,
      });
      const ws = new WebSocket(`${proto}//${window.location.host}/api/pty/${encodeURIComponent(runId)}?${params}`);
      const sendJson = (obj: unknown) => {
        if (ws.readyState === WebSocket.OPEN) {
          ws.send(JSON.stringify(obj));
        }
      };
      // Set once the stream ended on its own terms or this view let go: a
      // close after that is expected.
      let ended = false;
      // Bound before the socket opens: the first snapshot can follow the
      // handshake immediately.
      ws.onmessage = (ev) => {
        let frame: TerminalFrame;
        try {
          frame = JSON.parse(String(ev.data)) as TerminalFrame;
        } catch {
          return;
        }
        if (frame.type === "exit" || frame.type === "error") ended = true;
        onFrame(frame);
        if (frame.type === "snapshot" || frame.type === "data") sendJson({ type: "ack", seq: frame.seq });
      };
      await new Promise<void>((resolve, reject) => {
        ws.onopen = () => resolve();
        ws.onerror = () => reject(new Error("WebSocket PTY connection failed"));
        // A close before opening, without an error event, would hang here.
        ws.onclose = () => reject(new Error("WebSocket PTY connection closed"));
      });
      // Closed by the server (stopped, or replaced by another view): say so
      // instead of showing a connected terminal that drops input.
      ws.onclose = () => {
        if (!ended) onFrame({ type: "error", message: "The terminal connection closed" });
        ended = true;
      };
      return {
        writeUtf8: (text) => sendJson({ type: "input", data_b64: encodeStringBase64(text) }),
        writeBinary: (binary) =>
          sendJson({ type: "input", data_b64: encodeBinaryStringBase64(binary) }),
        resize: (c, r) => sendJson({ type: "resize", cols: c, rows: r }),
        detach: (releaseHost) => {
          // The dev server sends no reply: report the request as done.
          ended = true;
          sendJson({ type: "detach", release_host: releaseHost });
          ws.close();
          return Promise.resolve(true);
        },
        finishWithHandoff: () => sendJson({ type: "finish_with_handoff" }),
      };
    },
  };
}

// `vite build --mode demo` is the website's recorded demo; other builds drop it.
export const transport: DesktopTransport =
  import.meta.env.MODE === "demo"
    ? createDemoTransport()
    : isTauriRuntime()
      ? createTauriTransport()
      : createHttpTransport();
