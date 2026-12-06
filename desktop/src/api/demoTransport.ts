// The website's interactive demo (`pnpm build:demo`): the real app on
// responses recorded from desktop-dev-server by desktop/demo/record.mjs.
// Reading works as in the app; anything that would run, change, or ship
// something says it's a recording instead.

import fixture from "../../demo/fixture.json";
import type { DesktopTransport } from "./transport";

const DEMO = "This is a recording of the desktop app. Download Model Router to run tasks on your own code.";

const ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/;

export function createDemoTransport(): DesktopTransport {
  // Everything happens in here, so builds that never call this drop the fixture.
  const calls = fixture.calls as Record<string, unknown>;

  // Recorded timestamps move so the newest one lands just before the page
  // loaded, and the clock stops there: the run reads as just finished, and a
  // stage waiting on you doesn't grow while the page stays open.
  const newest = Math.max(
    ...JSON.stringify(calls)
      .match(/"\d{4}-\d{2}-\d{2}T[^"]+"/g)!
      .map((s) => Date.parse(s.slice(1, -1)))
      .filter((t) => !Number.isNaN(t) && t <= Date.parse(fixture.recorded_at)),
  );
  const frozen = Date.now();
  const shift = frozen - 8_000 - newest;
  Date.now = () => frozen;

  const moved = <T,>(value: T): T => {
    if (typeof value === "string" && ISO.test(value)) return new Date(Date.parse(value) + shift).toISOString() as T;
    if (Array.isArray(value)) return value.map(moved) as T;
    if (value && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, moved(v)])) as T;
    }
    return value;
  };

  async function recorded<T>(key: string): Promise<T> {
    const value = calls[key] as (T & { error?: string }) | undefined;
    if (value === undefined) throw new Error(DEMO);
    if (value && typeof value === "object" && "error" in value && value.error) throw new Error(value.error);
    return moved(structuredClone(value)) as T;
  }

  const refuse = async (): Promise<never> => {
    throw new Error(DEMO);
  };

  return {
    health: () => recorded("health"),
    listRecentProjects: () => recorded("list_recent_projects"),
    openProject: () => recorded("open_project"),
    pickFolder: async () => null,
    pickFiles: async () => null,
    trustReview: async () => null,
    trustApprove: refuse,
    trustRevoke: refuse,
    saveWorkflow: refuse,
    async previewRun(_project, workflow, task) {
      const preview = await recorded<{ workflow: string; text: string }>(`preview_run:${workflow}`);
      return { ...preview, text: preview.text.replaceAll("<your task>", task.trim() || "<your task>") };
    },
    listRuns: () => recorded("list_runs"),
    getRun: (_project, runId) => recorded(`get_run:${runId}`),
    startRun: refuse,
    adoptDetached: async () => [],
    cancelRun: refuse,
    confirmStage: refuse,
    retryStage: refuse,
    retryCandidate: refuse,
    takeOver: refuse,
    allowRepair: refuse,
    editHandoff: refuse,
    forkRun: refuse,
    getRunDiff: (_project, runId, stageId) => recorded(`get_run_diff:${runId}:${stageId ?? ""}`),
    getHandoffs: (_project, runId) => recorded(`get_handoffs:${runId}`),
    getRunActivity: (_project, runId) => recorded(`get_run_activity:${runId}`),
    applyWorktreePlan: refuse,
    applyWorktree: refuse,
    shipPlan: (_project, runId) => recorded(`ship_plan:${runId}`),
    shipConfirmStage: refuse,
    shipApply: refuse,
    doctor: () => recorded("doctor"),
    refreshCatalog: (_project, harness) => recorded(`refresh_catalog:${harness}`),
    getStats: (_project, allProjects) => recorded(allProjects ? "get_stats:all" : "get_stats"),
    listSchedules: () => recorded("list_schedules"),
    approveSchedule: refuse,
    shellEnvStatus: () => recorded("shell_env_status"),
    refreshShellEnv: () => recorded("shell_env_status"),
    quitStatus: () => recorded("quit_status"),
    confirmShutdown: async () => [],
    setBadgeCount: async () => {},
    openExternal: (url) => void window.open(url, "_blank", "noopener,noreferrer"),
    subscribeEvents: () => () => {},
    onQuitRequested: () => () => {},
    updateStatus: async () => ({
      current_version: fixture.calls.health.version,
      phase: "unsupported",
      reason: "The website demo doesn't update; the installed app does.",
    }),
    checkForUpdates: async () => {},
    restartToUpdate: async () => {},
    onUpdateStatus: () => () => {},
    onMenu: () => () => {},
    attachPty: refuse,
  };
}
