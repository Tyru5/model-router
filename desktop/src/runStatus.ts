// Plain-language status for runs and stages, derived from the backend DTOs.
import type { AttemptDto, RunDto, RunListItem, StageConfig, StageStateDto } from "./api/types";

export type Cell = "done" | "running" | "live" | "gate" | "next" | "failed" | "stopped" | "off";
export type Tint = "teal" | "warn" | "red" | "water" | "ok" | "none";

export const ATTENTION = ["interactive", "awaiting_confirmation", "failed", "blocked"];

/** En spaces keep the dot readable in Instrument Sans, which sets spaces narrow. */
export const SEP = "\u2002·\u2002";

/**
 * A run waits on the user when its status says so, or a terminal is live for
 * it here or left running in the background (a detached run reads `running`).
 */
export function needsYou(item: RunListItem): boolean {
  return (
    ATTENTION.includes(item.summary.status) ||
    item.has_ready_handoff ||
    item.interactive_live ||
    item.has_detached_terminal
  );
}

export function stageLabel(stage: Pick<StageConfig, "harness" | "model">): string {
  return `${stage.harness}${SEP}${stage.model}`;
}

export function stageCell(stage: StageConfig, state?: StageStateDto): Cell {
  if (stage.enabled === false) return "off";
  switch (state?.status) {
    case "complete":
      return "done";
    case "running":
      return "running";
    case "interactive":
      return "live";
    case "awaiting_confirmation":
      return "gate";
    case "failed":
    case "blocked":
      return "failed";
    case "cancelled":
      return "stopped";
    case "skipped":
      return "off";
    default:
      return "next";
  }
}

const working = (run: RunDto) => run.status === "running" || run.status === "interactive";

/** `live`: an interactive terminal is attached to the current stage, whatever its saved status. */
export function runCells(run: RunDto, live = false): Cell[] {
  return run.workflow.stages.map((s, i) =>
    live && working(run) && i === run.cursor && s.enabled !== false ? "live" : stageCell(s, run.stages[i]),
  );
}

function ms(a: AttemptDto): number | null {
  if (!a.finished_at) return null;
  return new Date(a.finished_at).getTime() - new Date(a.started_at).getTime();
}

export function formatDuration(totalMs: number): string {
  const s = Math.max(0, Math.round(totalMs / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

export function stageDuration(state?: StageStateDto): string | null {
  const total = (state?.attempts ?? []).map(ms).reduce<number | null>(
    (sum, v) => (v == null ? sum : (sum ?? 0) + v),
    null,
  );
  return total == null ? null : formatDuration(total);
}

export function cellText(cell: Cell, state?: StageStateDto): string {
  switch (cell) {
    case "done": {
      const d = stageDuration(state);
      return d ? `Done${SEP}${d}` : "Done";
    }
    case "running":
      return "Running";
    case "live":
      return "Your turn";
    case "gate":
      return "Check handoff";
    case "failed":
      return state?.status === "blocked" ? "Blocked" : "Failed";
    case "stopped":
      return "Cancelled";
    case "off":
      return "Off";
    default:
      return "Waiting";
  }
}

export function stageModelText(stage: StageConfig, cell: Cell): string {
  if (cell !== "off" && stage.fan_out?.candidates.length) return `${stage.fan_out.candidates.length} models, best result continues`;
  // Ship runs no model: the router commits on a new branch.
  if (stage.role === "ship") return `router${SEP}new branch`;
  return stageLabel(stage);
}

/** Next enabled stage after `index`, if any. */
export function nextStage(run: RunDto, index: number): StageConfig | undefined {
  return run.workflow.stages.slice(index + 1).find((s) => s.enabled !== false);
}

export function relativeTime(iso: string): string {
  const diff = Date.now() - new Date(iso).getTime();
  const m = Math.round(diff / 60000);
  if (m < 1) return "now";
  if (m < 60) return `${m}m`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h}h`;
  return `${Math.round(h / 24)}d`;
}

export type RunGroup = "needs" | "running" | "finished";

export function runGroup(item: RunListItem): RunGroup {
  if (needsYou(item)) return "needs";
  if (item.active || item.summary.status === "running" || item.summary.status === "pending") return "running";
  return "finished";
}

export function runRowStatus(item: RunListItem): { text: string; tint: Tint } {
  const s = item.summary;
  if (item.has_ready_handoff) return { text: "Handoff ready to finish", tint: "teal" };
  if (item.interactive_live) return { text: "Your turn in the terminal", tint: "teal" };
  if (item.has_detached_terminal) return { text: "Running in the background", tint: "teal" };
  switch (s.status) {
    case "interactive":
      return item.interactive_live || item.has_detached_terminal
        ? { text: "Your turn in the terminal", tint: "teal" }
        : { text: "Your turn", tint: "teal" };
    case "awaiting_confirmation":
      return { text: "Check a handoff to continue", tint: "warn" };
    case "failed":
      return { text: "Failed", tint: "red" };
    case "blocked":
      return { text: "Blocked", tint: "red" };
    case "complete":
      return { text: "Done", tint: "ok" };
    case "cancelled":
      return { text: "Cancelled", tint: "none" };
    default:
      return item.active
        ? { text: `Running${SEP}${s.complete_stages}/${s.enabled_stages} stages`, tint: "water" }
        : { text: `Paused${SEP}${s.complete_stages}/${s.enabled_stages} stages`, tint: "none" };
  }
}
