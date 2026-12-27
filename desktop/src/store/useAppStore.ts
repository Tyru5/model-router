import { create } from "zustand";
import { transport } from "../api/transport";
import { needsYou } from "../runStatus";
import type {
  Attachment,
  ApplyPlanDto,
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
  ShipPlanDto,
  StageHandoffDto,
  StatsDto,
  TrustReviewDto,
  UpdateStatus,
  WorkflowConfig,
} from "../api/types";

export type MainView = "new" | "runs" | "workflows" | "harnesses";
export type RunTab = "feed" | "terminal" | "changes" | "handoffs";
export type SettingsSection = "general" | "project" | "environment" | "shortcuts" | "about";

export const SIDEBAR_WIDTH = { default: 264, min: 220, max: 480 };
const SIDEBAR_KEY = "mr.sidebar";

function loadSidebar(): { open: boolean; width: number } {
  try {
    const saved = JSON.parse(localStorage.getItem(SIDEBAR_KEY) ?? "{}") as { open?: unknown; width?: unknown };
    const width = typeof saved.width === "number" ? saved.width : SIDEBAR_WIDTH.default;
    return {
      open: saved.open !== false,
      width: Math.min(SIDEBAR_WIDTH.max, Math.max(SIDEBAR_WIDTH.min, width)),
    };
  } catch {
    return { open: true, width: SIDEBAR_WIDTH.default };
  }
}

function saveSidebar(open: boolean, width: number) {
  try {
    localStorage.setItem(SIDEBAR_KEY, JSON.stringify({ open, width }));
  } catch {}
}

interface AppStore {
  view: MainView;
  runTab: RunTab;
  recentProjects: ProjectInfo[];
  activeProject: ProjectSettingsDto | null;
  selectedWorkflowName: string;
  taskDraft: string;
  /** Files, uploads, and repositories attached to the task draft. */
  taskAttachments: Attachment[];
  worktreeMode: boolean;

  runs: RunListItem[];
  activeRunId: string | null;
  activeRun: RunDetailDto | null;
  runDiff: RunDiffDto | null;
  runHandoffs: StageHandoffDto[];

  preview: PreviewDto | null;
  trustModal: TrustReviewDto | null;
  shipModal: ShipPlanDto | null;
  applyModal: ApplyPlanDto | null;
  quitModal: QuitStatusDto | null;
  /** What the quit dialog ends in: quitting, or restarting into an update. */
  quitIntent: "quit" | "restart";

  settings: SettingsSection | null;
  sidebarOpen: boolean;
  sidebarWidth: number;
  update: UpdateStatus | null;

  doctor: DoctorBundleDto | null;
  loadingHarnesses: boolean;
  catalogs: Record<string, CatalogDto>;
  /** Harnesses whose model list is being read, or why it failed. */
  catalogState: Record<string, "loading" | { error: string }>;
  stats: StatsDto | "idle" | "loading" | null;
  schedules: ScheduleDto[];
  shellEnv: ShellEnvStatus | null;

  attentionCount: number;
  busy: string | null;
  toast: { kind: "info" | "error" | "success"; text: string } | null;

  setView: (view: MainView) => void;
  openSettings: (section?: SettingsSection) => void;
  closeSettings: () => void;
  toggleSidebar: () => void;
  setSidebarWidth: (width: number) => void;
  receiveUpdate: (status: UpdateStatus) => void;
  checkForUpdates: () => Promise<void>;
  restartToUpdate: () => Promise<void>;
  ensureDoctor: () => Promise<void>;
  ensureCatalog: (harness: string) => Promise<void>;
  setRunTab: (tab: RunTab) => void;
  setSelectedWorkflow: (name: string) => void;
  setTaskDraft: (text: string) => void;
  setTaskAttachments: (items: Attachment[]) => void;
  setWorktreeMode: (v: boolean) => void;
  clearToast: () => void;
  notify: (kind: "info" | "error" | "success", text: string) => void;

  bootstrap: () => Promise<void>;
  openProject: (path: string, startupProjects?: ProjectInfo[]) => Promise<void>;
  refreshRuns: () => Promise<void>;
  selectRun: (runId: string) => Promise<void>;
  /** Resolves true when both reads succeeded and their results now show. */
  refreshRunArtifacts: (runId: string) => Promise<boolean>;

  requestPreview: () => Promise<void>;
  closePreview: () => void;
  saveWorkflow: (wf: WorkflowConfig) => Promise<boolean>;
  startRun: () => Promise<void>;

  approveTrust: () => Promise<void>;
  revokeTrust: () => Promise<void>;
  dismissTrustModal: () => void;
  openTrustModal: () => Promise<void>;

  confirmStage: () => Promise<void>;
  cancelRun: () => Promise<void>;
  retryStage: (interactive: boolean, model?: string | null) => Promise<void>;
  takeOver: () => Promise<void>;
  allowRepair: () => Promise<void>;
  editHandoff: (summary: string) => Promise<void>;
  forkRun: (stageId: string, model?: string | null) => Promise<void>;
  openApplyPlan: () => Promise<void>;
  executeApply: (checkOnly: boolean) => Promise<void>;
  closeApplyModal: () => void;

  openShipPlan: () => Promise<void>;
  closeShipModal: () => void;
  executeShip: (digest: string) => Promise<void>;
  confirmShipStage: (digest: string) => Promise<void>;

  loadHarnessesData: () => Promise<void>;
  loadHarnessStats: () => Promise<void>;
  refreshCatalog: (harness: string) => Promise<void>;
  approveSchedule: (id: string) => Promise<void>;
  refreshShellEnv: () => Promise<void>;
  jumpToNextAttention: () => Promise<void>;
  openQuitCheck: () => Promise<void>;
  closeQuitModal: () => void;
  confirmQuit: (leaveInteractive: boolean) => Promise<void>;

  handleStreamFrame: (frame: RunStreamFrame) => void;
}

/** Bumped by each `openProject`: only the latest one may finish. */
let openTicket = 0;
/** Bumped by each `loadHarnessesData`, for the same reason. */
let harnessesTicket = 0;
// Model lists and harness reports depend on the project and its trust. Each
// reset bumps the epoch so a read started before it can't write back.
let catalogEpoch = 0;
function freshCatalogs() {
  catalogEpoch += 1;
  return { doctor: null, catalogs: {}, catalogState: {} };
}

/** Whether `project` is still the open project. */
function isProject(get: () => AppStore, project: string): boolean {
  return get().activeProject?.project.path === project;
}

/** Whether `project` and `runId` are still what the user has open. */
/** Bumped per refreshRuns call: only the newest one applies its result. */
let runsSeq = 0;
/** The same for refreshRunArtifacts: an older, slower read mustn't overwrite a newer one. */
let artifactsSeq = 0;

function isCurrent(get: () => AppStore, project: string, runId: string): boolean {
  return isProject(get, project) && get().activeRunId === runId;
}

/**
 * After a start, fork, or retry: open the terminal of a run that already
 * stopped at an interactive stage. Its `done` frame can arrive before the
 * store selects the run, and is then dropped.
 */
function openTerminalIfWaiting(get: () => AppStore, set: (p: Partial<AppStore>) => void, project: string, runId: string) {
  const r = get().activeRun;
  if (
    isCurrent(get, project, runId) &&
    r?.run.id === runId &&
    r.run.status === "interactive" &&
    !r.active &&
    !r.has_detached_terminal
  ) {
    set({ runTab: "terminal" });
  }
}

export const useAppStore = create<AppStore>((set, get) => ({
  view: "new",
  runTab: "feed",
  recentProjects: [],
  activeProject: null,
  selectedWorkflowName: "",
  taskDraft: "",
  taskAttachments: [],
  worktreeMode: false,

  runs: [],
  activeRunId: null,
  activeRun: null,
  runDiff: null,
  runHandoffs: [],

  preview: null,
  trustModal: null,
  shipModal: null,
  applyModal: null,
  quitModal: null,
  quitIntent: "quit",

  settings: null,
  sidebarOpen: loadSidebar().open,
  sidebarWidth: loadSidebar().width,
  update: null,

  doctor: null,
  loadingHarnesses: false,
  catalogs: {},
  catalogState: {},
  stats: null,
  schedules: [],
  shellEnv: null,

  attentionCount: 0,
  busy: null,
  toast: null,

  setView: (view) => {
    set({ view });
    if (view === "harnesses") {
      void get().loadHarnessesData();
    } else if (view === "runs") {
      void get().refreshRuns();
    }
  },
  openSettings: (section) => set((s) => ({ settings: section ?? s.settings ?? "general" })),
  closeSettings: () => set({ settings: null }),
  toggleSidebar: () =>
    set((s) => {
      saveSidebar(!s.sidebarOpen, s.sidebarWidth);
      return { sidebarOpen: !s.sidebarOpen };
    }),
  setSidebarWidth: (width) => {
    const w = Math.round(Math.min(SIDEBAR_WIDTH.max, Math.max(SIDEBAR_WIDTH.min, width)));
    saveSidebar(true, w);
    set({ sidebarWidth: w, sidebarOpen: true });
  },

  receiveUpdate(next) {
    const prev = get().update;
    set({ update: next });
    const v = next.current_version;
    if (next.phase === "up_to_date" && next.manual) {
      get().notify("success", `Model Router ${v} is the latest version.`);
    } else if (next.phase === "error" && (next.manual || next.version)) {
      // An automatic check that can't reach the feed stays quiet (Settings
      // shows it); a release that was found but failed to install is news.
      get().notify("error", next.message);
    } else if (next.phase === "ready" && prev?.phase !== "ready") {
      get().notify("info", `Model Router ${next.version} is installed. Restart to start using it.`);
    }
  },

  async checkForUpdates() {
    try {
      await transport.checkForUpdates();
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async restartToUpdate() {
    const status = await transport.quitStatus().catch(() => ({
      active_runs: 0,
      live_terminals: 0,
      attention_count: 0,
    }));
    if (status.active_runs > 0 || status.live_terminals > 0) {
      set({ quitModal: status, quitIntent: "restart" });
      return;
    }
    try {
      await transport.restartToUpdate(true);
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async ensureDoctor() {
    const project = get().activeProject?.project.path;
    if (!project || get().doctor) return;
    const epoch = catalogEpoch;
    const doctor = await transport.doctor(project).catch(() => null);
    if (doctor && epoch === catalogEpoch && isProject(get, project) && !get().doctor) set({ doctor });
  },

  async ensureCatalog(harness) {
    const project = get().activeProject?.project.path;
    if (!project || !harness || get().catalogs[harness] || get().catalogState[harness] === "loading") return;
    set((s) => ({ catalogState: { ...s.catalogState, [harness]: "loading" } }));
    const epoch = catalogEpoch;
    const current = () => epoch === catalogEpoch && isProject(get, project);
    try {
      const cat = await transport.refreshCatalog(project, harness);
      if (!current()) return;
      set((s) => {
        const { [harness]: _, ...rest } = s.catalogState;
        return { catalogs: { ...s.catalogs, [harness]: cat }, catalogState: rest };
      });
    } catch (err) {
      if (!current()) return;
      const error = err instanceof Error ? err.message : String(err);
      set((s) => ({ catalogState: { ...s.catalogState, [harness]: { error } } }));
    }
  },

  setRunTab: (runTab) => set({ runTab }),
  setSelectedWorkflow: (selectedWorkflowName) => set({ selectedWorkflowName }),
  setTaskDraft: (taskDraft) => set({ taskDraft }),
  setTaskAttachments: (taskAttachments) => set({ taskAttachments }),
  setWorktreeMode: (worktreeMode) => set({ worktreeMode }),
  clearToast: () => set({ toast: null }),
  notify: (kind, text) => set({ toast: { kind, text } }),

  async bootstrap() {
    try {
      const [health, recent, shellEnv] = await Promise.all([
        // An unauthorized dev server says so instead of leaving a blank app.
        transport.health(),
        transport.listRecentProjects().catch(() => [] as ProjectInfo[]),
        transport.shellEnvStatus().catch(() => null),
      ]);
      set({ recentProjects: recent, shellEnv });

      const initialPath =
        ("default_project" in health && health.default_project) || recent[0]?.path;
      if (initialPath) {
        await get().openProject(initialPath, recent);
        // Open straight onto a run that is waiting on the user.
        const waiting = get().runs.find(needsYou);
        if (waiting) await get().selectRun(waiting.summary.id);
      }
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async openProject(path, startupProjects) {
    const ticket = ++openTicket;
    set({ busy: "Opening project…" });
    try {
      const opened = await transport.openProject(path);
      // Opening moves this project to the front. If it was already first at
      // startup, avoid checking Git and config in every recent project again.
      const recent =
        startupProjects?.[0]?.path === opened.project.path
          ? startupProjects
          : await transport.listRecentProjects().catch(() => get().recentProjects);
      // A later click on another project wins, whichever answers first.
      if (ticket !== openTicket) return;
      const firstWf = opened.settings.workflows[0]?.name ?? "";
      set({
        activeProject: opened,
        recentProjects: recent,
        selectedWorkflowName: firstWf,
        trustModal: opened.project.trust_review ?? null,
        activeRunId: null,
        activeRun: null,
        runs: [],
        runDiff: null,
        runHandoffs: [],
        // Everything below belongs to the previous project.
        preview: null,
        shipModal: null,
        applyModal: null,
        loadingHarnesses: false,
        stats: null,
        schedules: [],
        ...freshCatalogs(),
        busy: null,
      });
      await transport.adoptDetached(opened.project.path, 100, 30).catch(() => []);
      await get().refreshRuns();
      if (ticket === openTicket && get().view === "harnesses") void get().loadHarnessesData();
    } catch (err) {
      if (ticket !== openTicket) return;
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async refreshRuns() {
    const project = get().activeProject?.project.path;
    if (!project) return;
    // Responses can arrive after the user switched project or run: drop them
    // rather than show one run while actions target another.
    // Calls overlap (every state frame starts one): an older one finishing
    // last would show a finished run as running again.
    const seq = ++runsSeq;
    const stillProject = () => seq === runsSeq && get().activeProject?.project.path === project;
    try {
      const runs = await transport.listRuns(project);
      if (!stillProject()) return;
      const attention = runs.filter(needsYou).length;
      set({ runs, attentionCount: attention });
      const activeRunId = get().activeRunId;
      if (activeRunId) {
        const detail = await transport.getRun(project, activeRunId).catch(() => null);
        if (detail && stillProject() && get().activeRunId === activeRunId) set({ activeRun: detail });
      }
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async selectRun(runId) {
    const project = get().activeProject?.project.path;
    if (!project) return;
    const switching = get().activeRunId !== runId;
    // Never show one run while actions would target another.
    set(
      switching
        ? {
            activeRunId: runId,
            activeRun: null,
            runDiff: null,
            runHandoffs: [],
            applyModal: null,
            shipModal: null,
            view: "runs",
          }
        : { view: "runs" },
    );
    try {
      const detail = await transport.getRun(project, runId);
      if (get().activeRunId !== runId || get().activeProject?.project.path !== project) return;
      // Only a newly selected run picks the tab, so a refresh never pulls the
      // view back into a terminal the user just left running. Attaching
      // launches the harness, so only a terminal already running opens on
      // its own; a stage waiting to start opens from its banner.
      const terminalRunning = detail.interactive_live || detail.has_detached_terminal;
      const runTab = switching
        ? terminalRunning
          ? "terminal"
          : get().runTab === "terminal"
            ? "feed"
            : get().runTab
        : get().runTab;
      set({ activeRun: detail, runTab });
      await get().refreshRunArtifacts(runId);
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async refreshRunArtifacts(runId) {
    const project = get().activeProject?.project.path;
    // A read for a run no longer shown takes no turn: it would supersede the
    // shown run's read and then be dropped itself.
    if (!project || !isCurrent(get, project, runId)) return false;
    const seq = ++artifactsSeq;
    let ok = true;
    const [diff, handoffs] = await Promise.all([
      transport.getRunDiff(project, runId).catch((): RunDiffDto => {
        ok = false;
        return { run_id: runId, files: [], patch: "", note: "Couldn't load this run's changes." };
      }),
      transport.getHandoffs(project, runId).catch(() => {
        ok = false;
        return [] as StageHandoffDto[];
      }),
    ]);
    if (seq !== artifactsSeq || !isCurrent(get, project, runId)) return false;
    set({ runDiff: diff, runHandoffs: handoffs });
    return ok;
  },

  async requestPreview() {
    const { activeProject, selectedWorkflowName, taskDraft } = get();
    if (!activeProject) return;
    set({ busy: "Building dry-run preview…" });
    const project = activeProject.project.path;
    try {
      const preview = await transport.previewRun(project, selectedWorkflowName, taskDraft.trim() || "(preview task)");
      set(isProject(get, project) ? { preview, busy: null } : { busy: null });
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  closePreview: () => set({ preview: null }),

  async saveWorkflow(wf) {
    const project = get().activeProject?.project.path;
    if (!project) return false;
    set({ busy: "Saving workflow…" });
    try {
      const updated = await transport.saveWorkflow(project, wf);
      set(
        isProject(get, project)
          ? { activeProject: updated, selectedWorkflowName: wf.name, busy: null }
          : { busy: null },
      );
      get().notify("success", `Saved workflow "${wf.name}"`);
      return true;
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
      return false;
    }
  },

  async startRun() {
    const { activeProject, selectedWorkflowName, taskDraft, taskAttachments, worktreeMode } = get();
    if (!activeProject) return;
    if (!taskDraft.trim()) {
      get().notify("error", "Enter a task description before starting a run.");
      return;
    }
    set({ busy: taskAttachments.length ? "Copying attachments and starting run…" : "Starting run…" });
    const project = activeProject.project.path;
    try {
      const detail = await transport.startRun({
        project,
        workflow: selectedWorkflowName,
        task: taskDraft.trim(),
        worktree: worktreeMode,
        attachments: taskAttachments,
      });
      if (!isProject(get, project)) {
        set({ busy: null });
        get().notify("info", `Started run ${detail.run.id} in ${project}`);
        return;
      }
      // A first interactive stage opens its terminal on the `done` frame.
      set({
        activeRunId: detail.run.id,
        activeRun: detail,
        runDiff: null,
        runHandoffs: [],
        applyModal: null,
        shipModal: null,
        taskDraft: "",
        taskAttachments: [],
        view: "runs",
        runTab: "feed",
        busy: null,
        // An error from an earlier attempt to start no longer applies.
        toast: null,
      });
      await get().refreshRuns();
      openTerminalIfWaiting(get, set, project, detail.run.id);
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async approveTrust() {
    const review = get().trustModal;
    const project = get().activeProject?.project.path;
    if (!project || !review) return;
    set({ busy: "Approving project trust…" });
    try {
      // Bound to the config shown in the dialog; refused if it changed since.
      const updated = await transport.trustApprove(review.project, review.digest);
      // Model lists read before trust left out the project's providers and adapters.
      set(
        isProject(get, project)
          ? { activeProject: updated, trustModal: null, busy: null, ...freshCatalogs() }
          : { busy: null },
      );
      get().notify("success", "Project config trusted.");
      // Schedules become approvable once the config is trusted.
      if (isProject(get, project) && get().view === "harnesses") void get().loadHarnessesData();
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async revokeTrust() {
    const project = get().activeProject?.project.path;
    if (!project) return;
    try {
      const updated = await transport.trustRevoke(project);
      if (isProject(get, project)) set({ activeProject: updated, trustModal: null, ...freshCatalogs() });
      get().notify("info", "Project trust revoked.");
      if (isProject(get, project) && get().view === "harnesses") void get().loadHarnessesData();
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  dismissTrustModal: () => set({ trustModal: null }),
  async openTrustModal() {
    const project = get().activeProject?.project.path;
    if (!project) return;
    const cached = get().activeProject?.project.trust_review ?? null;
    // The config may have changed since the project opened, and approval is
    // bound to the file as it is now.
    const review = await transport.trustReview(project).catch(() => cached);
    if (!isProject(get, project)) return;
    if (review && review.digest === cached?.digest) {
      set({ trustModal: review });
    } else {
      // Reload the project: its settings changed with the config, and
      // opening it shows the new review, if any.
      await get().openProject(project);
    }
  },

  async confirmStage() {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    try {
      const detail = await transport.confirmStage(project, runId);
      if (isCurrent(get, project, runId)) set({ activeRun: detail });
      await get().refreshRuns();
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async cancelRun() {
    const runId = get().activeRunId;
    if (!runId) return;
    try {
      const cancelled = await transport.cancelRun(runId);
      get().notify(
        "info",
        cancelled ? "Stopping the run…" : "Nothing to stop: no stage of this run is running here.",
      );
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async retryStage(interactive, model) {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    try {
      const detail = await transport.retryStage({
        project,
        run_id: runId,
        interactive,
        model: model ?? null,
      });
      // An interactive retry opens its terminal when the worker reaches the
      // stage (the `done` frame), not before it can attach.
      if (isCurrent(get, project, runId)) set({ activeRun: detail, runTab: "feed" });
      await get().refreshRuns();
      openTerminalIfWaiting(get, set, project, runId);
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async takeOver() {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    try {
      const detail = await transport.takeOver(project, runId);
      if (isCurrent(get, project, runId)) set({ activeRun: detail, runTab: "terminal" });
      await get().refreshRuns();
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async allowRepair() {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    try {
      const detail = await transport.allowRepair(project, runId);
      if (isCurrent(get, project, runId)) set({ activeRun: detail });
      await get().refreshRuns();
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async editHandoff(summary) {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    try {
      const detail = await transport.editHandoff(project, runId, summary);
      if (isCurrent(get, project, runId)) set({ activeRun: detail });
      await get().refreshRunArtifacts(runId);
      get().notify("success", "Handoff updated.");
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async forkRun(stageId, model) {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    try {
      const detail = await transport.forkRun({
        project,
        run_id: runId,
        stage_id: stageId,
        model: model ?? null,
      });
      if (isProject(get, project)) {
        set({
          activeRunId: detail.run.id,
          activeRun: detail,
          runDiff: null,
          runHandoffs: [],
          applyModal: null,
          shipModal: null,
          runTab: "feed",
        });
      }
      await get().refreshRuns();
      openTerminalIfWaiting(get, set, project, detail.run.id);
      get().notify("success", `Forked run ${detail.run.id}`);
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async openApplyPlan() {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    set({ busy: "Computing changes to apply…" });
    try {
      const plan = await transport.applyWorktreePlan(project, runId);
      // Only the run still selected may show its preview: Apply acts on it.
      set(isCurrent(get, project, runId) && plan.run_id === runId ? { applyModal: plan, busy: null } : { busy: null });
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async executeApply(checkOnly) {
    const project = get().activeProject?.project.path;
    // Apply exactly the run and changes the dialog shows.
    const plan = get().applyModal;
    const runId = plan?.run_id;
    if (!project || !plan || !runId || runId !== get().activeRunId) return;
    set({ busy: checkOnly ? "Checking the patch…" : "Applying changes…" });
    try {
      const res = await transport.applyWorktree(project, runId, checkOnly, plan.digest);
      // Another run's dialog may have opened meanwhile: close only this one.
      set((st) => ({ applyModal: st.applyModal?.run_id === runId ? null : st.applyModal, busy: null }));
      get().notify(
        "success",
        checkOnly
          ? `Dry-run check passed (${res.applied_files} files).`
          : `Applied ${res.applied_files} files to checkout.`,
      );
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  closeApplyModal: () => set({ applyModal: null }),

  async openShipPlan() {
    const project = get().activeProject?.project.path;
    const runId = get().activeRunId;
    if (!project || !runId) return;
    set({ busy: "Generating ship plan & scanning secrets…" });
    try {
      const plan = await transport.shipPlan(project, runId);
      set(isCurrent(get, project, runId) && plan.run_id === runId ? { shipModal: plan, busy: null } : { busy: null });
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  closeShipModal: () => set({ shipModal: null }),

  async executeShip(digest) {
    const project = get().activeProject?.project.path;
    const runId = get().shipModal?.run_id;
    if (!project || !runId || runId !== get().activeRunId) return;
    set({ busy: "Shipping approved commit…" });
    try {
      const outcome = await transport.shipApply(project, runId, digest);
      set((st) => ({ shipModal: st.shipModal?.run_id === runId ? null : st.shipModal, busy: null }));
      if (outcome.error) {
        get().notify("error", `Ship failed: ${outcome.error}`);
      } else {
        get().notify("success", `Shipped branch ${outcome.branch ?? ""}`);
      }
      if (isCurrent(get, project, runId)) await get().selectRun(runId);
    } catch (err) {
      // The plan was used up: a retry needs a fresh preview.
      set((st) => ({ shipModal: st.shipModal?.run_id === runId ? null : st.shipModal, busy: null }));
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async confirmShipStage(digest) {
    const project = get().activeProject?.project.path;
    const runId = get().shipModal?.run_id;
    if (!project || !runId || runId !== get().activeRunId) return;
    set({ busy: "Confirming ship stage…" });
    try {
      const detail = await transport.shipConfirmStage(project, runId, digest);
      set((st) => ({ shipModal: st.shipModal?.run_id === runId ? null : st.shipModal, busy: null }));
      if (isCurrent(get, project, runId)) set({ activeRun: detail });
      await get().refreshRuns();
    } catch (err) {
      // A stale plan can't be confirmed again: a retry needs a fresh preview.
      set((st) => ({ shipModal: st.shipModal?.run_id === runId ? null : st.shipModal, busy: null }));
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async loadHarnessesData() {
    const project = get().activeProject?.project.path;
    if (!project) return;
    const ticket = ++harnessesTicket;
    const epoch = catalogEpoch;
    set({ loadingHarnesses: true, stats: "idle" });
    try {
      const [doctor, schedules, shellEnv] = await Promise.all([
        transport.doctor(project).catch(() => null),
        transport.listSchedules(project).catch(() => [] as ScheduleDto[]),
        transport.shellEnvStatus().catch(() => null),
      ]);
      // A later load wins, and a trust change since the start discards this
      // one (opening Harnesses again reloads).
      if (ticket !== harnessesTicket || epoch !== catalogEpoch || !isProject(get, project)) {
        if (ticket === harnessesTicket) set({ loadingHarnesses: false });
        return;
      }
      set({ doctor, schedules, shellEnv, loadingHarnesses: false });
    } catch {
      if (ticket === harnessesTicket) set({ loadingHarnesses: false });
    }
  },

  async loadHarnessStats() {
    const project = get().activeProject?.project.path;
    if (!project || get().stats !== "idle") return;
    const ticket = harnessesTicket;
    const epoch = catalogEpoch;
    set({ stats: "loading" });
    const stats = await transport.getStats(project, false).catch(() => null);
    if (ticket === harnessesTicket && epoch === catalogEpoch && isProject(get, project)) set({ stats });
  },

  async refreshCatalog(harness) {
    const project = get().activeProject?.project.path;
    if (!project) return;
    set({ busy: `Refreshing ${harness} catalog…` });
    const epoch = catalogEpoch;
    try {
      const cat = await transport.refreshCatalog(project, harness);
      if (epoch === catalogEpoch && isProject(get, project)) {
        set((s) => {
          const { [harness]: _, ...rest } = s.catalogState;
          return { catalogs: { ...s.catalogs, [harness]: cat }, catalogState: rest, busy: null };
        });
      } else {
        set({ busy: null });
      }
    } catch (err) {
      set({ busy: null });
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async approveSchedule(id) {
    const project = get().activeProject?.project.path;
    const digest = get().schedules.find((s) => s.id === id)?.digest;
    if (!project) return;
    try {
      if (!digest) throw new Error(`Schedule ${id} can't be approved as it stands; check its workflow`);
      // Bound to the definition shown; refused if it changed since.
      await transport.approveSchedule(project, id, digest);
      const schedules = await transport.listSchedules(project);
      if (isProject(get, project)) set({ schedules });
      get().notify("success", `Approved schedule ${id}`);
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async refreshShellEnv() {
    set({ busy: "Checking your login shell…" });
    try {
      const shellEnv = await transport.refreshShellEnv();
      set({ shellEnv, busy: null });
      get().notify("info", shellEnv.note ?? "Checked your login shell.");
    } catch (err) {
      set({ busy: null });
      void transport
        .shellEnvStatus()
        .then((shellEnv) => set({ shellEnv }))
        .catch(() => {});
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
  },

  async jumpToNextAttention() {
    const candidate = get().runs.find(needsYou);
    if (candidate) {
      await get().selectRun(candidate.summary.id);
    } else {
      get().notify("info", "No runs currently need input.");
    }
  },

  async openQuitCheck() {
    const status = await transport.quitStatus().catch(() => ({
      active_runs: 0,
      live_terminals: 0,
      attention_count: 0,
    }));
    set({ quitModal: status, quitIntent: "quit" });
  },

  closeQuitModal: () => set({ quitModal: null }),

  async confirmQuit(leaveInteractive) {
    try {
      if (get().quitIntent === "restart") await transport.restartToUpdate(leaveInteractive);
      else await transport.confirmShutdown(leaveInteractive);
    } catch (err) {
      get().notify("error", err instanceof Error ? err.message : String(err));
    }
    set({ quitModal: null });
  },

  handleStreamFrame(frame) {
    // Attention counts come from refreshRuns, for this project only; the
    // frames' counts span every project.
    const state = get();
    if (frame.type === "state") {
      if (frame.run.project !== state.activeProject?.project.path) return;
      if (state.activeRunId === frame.run_id && state.activeRun) {
        set({ activeRun: { ...state.activeRun, run: frame.run } });
        void get().refreshRunArtifacts(frame.run_id);
      }
      void get().refreshRuns();
    } else if (frame.type === "output") {
      if (state.activeRunId === frame.run_id && state.activeRun) {
        const merged = [...state.activeRun.logs, ...frame.lines].slice(-2000);
        set({
          activeRun: { ...state.activeRun, logs: merged },
        });
      }
    } else if (frame.type === "interactive_handoff") {
      if (state.activeRunId === frame.run_id && state.activeRun) {
        set({
          activeRun: { ...state.activeRun, ready_handoff: frame.handoff },
        });
      }
      get().notify("success", `Interactive stage wrote handoff for ${frame.run_id}`);
      void get().refreshRuns();
    } else if (frame.type === "terminal_ready") {
      if (state.activeRunId === frame.run_id && state.activeRun) {
        // The terminal opens on the `done` frame, once the worker has
        // reached the stage; this frame comes before it attaches.
        set({ activeRun: { ...state.activeRun, interactive_live: true } });
      }
    } else if (frame.type === "done") {
      if (frame.outcome.kind === "error") {
        get().notify("error", frame.outcome.message);
      }
      void get().refreshRuns();
      if (state.activeRunId === frame.run_id) {
        const id = frame.run_id;
        const project = state.activeProject?.project.path;
        if (state.view !== "runs") {
          // The user is elsewhere (Workflows, New run): refresh in place.
          // Selecting the run would leave that view and drop their edits.
          if (project) {
            void transport
              .getRun(project, id)
              .then((detail) => {
                if (isCurrent(get, project, id)) set({ activeRun: detail });
              })
              .catch(() => {});
            void get().refreshRunArtifacts(id);
          }
          return;
        }
        const reachedInteractive = frame.outcome.kind === "interactive";
        void get()
          .selectRun(id)
          .then(() => {
            // The driver stopped at an interactive stage: open its terminal,
            // as the TUI does. A harness the user just left running in the
            // background ends the same way, and stays closed.
            const r = get().activeRun;
            if (
              reachedInteractive &&
              r?.run.id === id &&
              r.run.status === "interactive" &&
              !r.active &&
              !r.has_detached_terminal
            ) {
              set({ runTab: "terminal" });
            }
          });
      }
    }
  },
}));
