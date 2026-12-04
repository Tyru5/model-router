// Lays a run out as lanes: one per stage, one clip per attempt, on a time or
// token axis. Pure functions of the run record, so the view only draws.
import type { AttemptDto, RunDto, StageConfig, StatsRowDto } from "./api/types";
import { formatDuration } from "./runStatus";

export type Axis = "time" | "tokens";

export type ClipKind = "done" | "running" | "failed" | "stopped" | "waiting" | "forecast";

/** `Clip.attempt` of a forecast clip: where a stage should land, from past runs. */
export const FORECAST = -3;

export interface Clip {
  stage: number;
  attempt: number; // index into the stage's attempts; -1 for a waiting clip, FORECAST for a forecast
  kind: ClipKind;
  /** Fractions of the axis, 0..1. */
  start: number;
  end: number;
  label: string;
  detail: string;
}

export interface Edge {
  /** The later stage's attempt that sent work back, and the attempt it started. */
  fromStage: number;
  toStage: number;
  x1: number;
  x2: number;
}

export interface Notch {
  stage: number;
  x: number;
}

export interface Layout {
  axis: Axis;
  clips: Clip[];
  edges: Edge[];
  notches: Notch[];
  ticks: { x: number; label: string }[];
  /** Fraction of the axis where "now" is, for a live run. */
  now: number | null;
  /** Wall time spanned, in ms. */
  spanMs: number;
  /** Expected wall time of the whole run from past runs, while it is live. */
  forecastMs: number | null;
  tokens: number;
}

const t = (iso: string) => new Date(iso).getTime();

export function attemptTokens(a: AttemptDto): number {
  const u = a.usage;
  if (!u) return 0;
  return (u.input_tokens ?? 0) + (u.output_tokens ?? 0);
}

/**
 * Wall time from the first attempt's start to the last one's end. An
 * unfinished attempt runs to `nowMs` only while the run is live; otherwise it
 * ends where it started, as the lanes draw it.
 */
export function runSpanMs(run: RunDto, live: boolean, nowMs: number): number | null {
  const all = run.stages.flatMap((s) => s?.attempts ?? []);
  if (!all.length) return null;
  const t0 = Math.min(...all.map((a) => t(a.started_at)));
  const t1 = Math.max(...all.map((a) => (a.finished_at ? t(a.finished_at) : live ? nowMs : t(a.started_at))));
  return Math.max(0, t1 - t0);
}

/**
 * A stage's median duration from past runs with its role, harness, and model.
 * Fan-out stages are never recorded in stats, so they have no forecast.
 */
export function stageMedianMs(rows: StatsRowDto[] | undefined, stage: StageConfig): StatsRowDto | undefined {
  if (stage.fan_out?.candidates.length) return undefined;
  return rows?.find((r) => r.role === stage.role && r.harness === stage.harness && r.model === stage.model);
}

export function runTokens(run: RunDto): number {
  return run.stages.reduce((n, s) => n + (s?.attempts ?? []).reduce((m, a) => m + attemptTokens(a), 0), 0);
}

function clipKind(a: AttemptDto, live: boolean): ClipKind {
  if (!a.finished_at) return live ? "running" : "stopped";
  if (a.status === "failed" || a.status === "blocked") return "failed";
  if (a.status === "cancelled") return "stopped";
  return "done";
}

/** "1,234" → "1.2k". */
export function shortTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1000) return `${Math.round(n / 100) / 10}k`;
  return String(n);
}

function niceStep(totalMs: number, maxTicks: number): number {
  const h = 3600e3;
  const steps = [1e3, 2e3, 5e3, 10e3, 15e3, 30e3, 60e3, 120e3, 300e3, 600e3, 900e3, 1800e3, h, 2 * h, 4 * h, 6 * h, 12 * h, 24 * h, 48 * h, 168 * h];
  return steps.find((s) => totalMs / s <= maxTicks) ?? Math.ceil(totalMs / maxTicks / (24 * h)) * 24 * h;
}

function tickLabel(ms: number, step: number): string {
  if (step < 60e3) return ms < 60e3 ? `${ms / 1000}s` : `${Math.floor(ms / 60e3)}m${ms % 60e3 ? ` ${(ms % 60e3) / 1000}s` : ""}`;
  if (ms < 3600e3) return `${ms / 60e3}m`;
  return `${Math.floor(ms / 3600e3)}h${ms % 3600e3 ? ` ${(ms % 3600e3) / 60e3}m` : ""}`;
}

/** Ruler ticks for a time axis `scaleMs` long, at most about `maxTicks` of them. */
export function timeTicks(scaleMs: number, maxTicks: number): { x: number; label: string }[] {
  const step = niceStep(scaleMs, Math.max(1, maxTicks));
  const ticks = [];
  // A label past 97% would run off the track's right edge.
  for (let ms = 0; ms <= scaleMs * 0.97; ms += step) ticks.push({ x: ms / scaleMs, label: tickLabel(ms, step) });
  return ticks;
}

/**
 * `live`: the run is working now, so unfinished attempts run to `nowMs`.
 * `waiting`: the run waits on the user at its cursor (a handoff check or ship
 * confirmation), drawn as a striped clip from the cursor stage's last finish.
 */
export function layoutRun(
  run: RunDto,
  opts: {
    axis: Axis;
    nowMs: number;
    live: boolean;
    waiting: boolean;
    maxTicks?: number;
    /** Median ms per stage from past runs with the same role, harness, and model. */
    forecast?: (number | null)[];
  },
): Layout {
  const maxTicks = Math.max(1, opts.maxTicks ?? 6);
  const stages = run.workflow.stages;
  const all: { stage: number; attempt: number; a: AttemptDto; s: number; e: number }[] = [];
  stages.forEach((_, i) =>
    (run.stages[i]?.attempts ?? []).forEach((a, k) => {
      const s = t(a.started_at);
      const e = a.finished_at ? t(a.finished_at) : opts.live ? opts.nowMs : s;
      all.push({ stage: i, attempt: k, a, s, e: Math.max(e, s) });
    }),
  );
  const origin = all.length ? Math.min(...all.map((x) => x.s)) : t(run.created_at);
  let last = all.length ? Math.max(...all.map((x) => x.e)) : origin;
  const waitStage = opts.waiting ? Math.min(run.cursor, stages.length - 1) : -1;
  if (opts.live || opts.waiting) last = Math.max(last, opts.nowMs);

  // While live, the running attempt and every stage still to come get a
  // forecast clip from past runs, so the scale holds still and the user sees
  // roughly when the run ends. The chain stops at a stage with no history.
  const ghosts: { stage: number; s: number; e: number; tail?: boolean }[] = [];
  let forecastComplete = false;
  if (opts.live && opts.axis === "time" && opts.forecast) {
    let at = opts.nowMs;
    let runningStage = -1;
    // Ship and checks-only stages run no harness: no history, and they are short.
    const noHarness = (i: number) => stages[i].role === "ship" || stages[i].execution === "checks-only";
    let complete = true;
    for (const x of all) {
      if (x.a.finished_at) continue;
      runningStage = Math.max(runningStage, x.stage);
      const med = opts.forecast[x.stage];
      if (med == null && !noHarness(x.stage)) complete = false;
      if (med != null && x.s + med > opts.nowMs) {
        ghosts.push({ stage: x.stage, s: opts.nowMs, e: x.s + med, tail: true });
        at = Math.max(at, x.s + med);
      }
    }
    // After a repair pass sends work back, the stages after the running one run again.
    // With nothing running (between attempts, or a fork that inherited its upstream
    // stages), the cursor is the next stage to run.
    const from = runningStage >= 0 ? runningStage + 1 : Math.max(run.cursor, 0);
    for (let i = from; i < stages.length; i++) {
      if (stages[i].enabled === false || noHarness(i)) continue;
      const med = opts.forecast[i];
      if (med == null) {
        complete = false;
        break;
      }
      ghosts.push({ stage: i, s: at, e: at + med });
      at += med;
    }
    if (ghosts.length) last = Math.max(last, at);
    forecastComplete = complete;
  }
  // An expected total only when every remaining stage has history.
  const forecastMs = ghosts.length && forecastComplete ? Math.max(...ghosts.map((g) => g.e)) - origin : null;
  const spanMs = Math.max((opts.live || opts.waiting ? opts.nowMs : last) - origin, 0);
  const extentMs = Math.max(last - origin, 1000);
  const tokens = all.reduce((n, x) => n + attemptTokens(x.a), 0);

  const clips: Clip[] = [];
  const pos = new Map<string, [number, number]>();
  const out: Layout = { axis: opts.axis, clips, edges: [], notches: [], ticks: [], now: null, spanMs, forecastMs, tokens };

  if (opts.axis === "time") {
    // Leave room after the last clip so a running edge never touches the border.
    const scale = extentMs * 1.04;
    for (const x of all) {
      const start = (x.s - origin) / scale;
      const end = (x.e - origin) / scale;
      pos.set(`${x.stage}:${x.attempt}`, [start, end]);
    }
    finish(timeTicks(scale, maxTicks), opts.live ? (opts.nowMs - origin) / scale : null, scale, origin);
  } else {
    // Attempts end to end by token spend, in start order; a token-less attempt keeps a sliver.
    const order = [...all].sort((p, q) => p.s - q.s);
    const floor = Math.max(tokens * 0.02, 1);
    const widths = order.map((x) => Math.max(attemptTokens(x.a), floor));
    const total = widths.reduce((n, w) => n + w, 0) * 1.04 || 1;
    let acc = 0;
    order.forEach((x, i) => {
      pos.set(`${x.stage}:${x.attempt}`, [acc / total, (acc + widths[i]) / total]);
      acc += widths[i];
    });
    const step =
      [1e3, 5e3, 10e3, 50e3, 100e3, 250e3, 500e3, 1e6, 2.5e6, 5e6, 10e6, 25e6, 50e6, 100e6].find((s) => total / s <= maxTicks) ??
      Math.ceil(total / maxTicks / 100e6) * 100e6;
    const ticks = [];
    for (let n = 0; n <= total; n += step) ticks.push({ x: n / total, label: `${shortTokens(n)} tok` });
    finish(ticks, null, null, origin);
  }

  function finish(ticks: { x: number; label: string }[], now: number | null, scale: number | null, org: number) {
    for (const x of all) {
      const [start, end] = pos.get(`${x.stage}:${x.attempt}`)!;
      const kind = clipKind(x.a, opts.live);
      const dur = formatDuration(x.e - x.s);
      const tok = attemptTokens(x.a);
      const label =
        kind === "running"
          ? `${dur} · running`
          : kind === "failed"
            ? `${x.a.status === "blocked" ? "blocked" : "failed"} · ${dur}`
            : opts.axis === "tokens"
              ? tok
                ? `${shortTokens(tok)} tok`
                : "no usage"
              : dur;
      clips.push({
        stage: x.stage,
        attempt: x.attempt,
        kind,
        start,
        end,
        label,
        detail: x.attempt > 0 ? `attempt ${x.attempt + 1}` : "",
      });
    }
    if (scale !== null) {
      for (const g of ghosts) {
        clips.push({
          stage: g.stage,
          attempt: FORECAST,
          kind: "forecast",
          start: (g.s - org) / scale,
          end: (g.e - org) / scale,
          // The running attempt's tail is its remaining time; its clip already says how long it has run.
          label: g.tail ? "" : `~${formatDuration(g.e - g.s)}`,
          detail: "",
        });
      }
    }
    if (waitStage >= 0 && scale !== null) {
      const mine = all.filter((x) => x.stage === waitStage);
      const from = mine.length ? Math.max(...mine.map((x) => x.e)) : opts.nowMs;
      clips.push({
        stage: waitStage,
        attempt: -1,
        kind: "waiting",
        start: (from - org) / scale,
        end: (opts.nowMs - org) / scale,
        label: "needs you",
        detail: "",
      });
    }
    out.ticks = ticks;
    out.now = now;
  }

  // A later attempt of a stage that follows an attempt of a later stage was
  // sent back by it: a repair pass. Draw the edge from that attempt.
  const edges = out.edges;
  for (const x of all) {
    if (x.attempt === 0) continue;
    const sender = all
      .filter((y) => y.stage > x.stage && y.e <= x.s + 50)
      .sort((p, q) => q.e - p.e)[0];
    if (!sender) continue;
    const prevSame = all.find((y) => y.stage === x.stage && y.attempt === x.attempt - 1);
    if (prevSame && prevSame.e > sender.s) continue;
    edges.push({
      fromStage: sender.stage,
      toStage: x.stage,
      x1: pos.get(`${sender.stage}:${sender.attempt}`)![1],
      x2: pos.get(`${x.stage}:${x.attempt}`)![0],
    });
  }

  // A notch where each stage handed over: the end of its last finished attempt.
  const notches = out.notches;
  stages.forEach((_, i) => {
    const st = run.stages[i];
    if (!st?.handoff) return;
    const done = all.filter((x) => x.stage === i && x.a.finished_at);
    if (!done.length) return;
    const lastAttempt = done[done.length - 1];
    notches.push({ stage: i, x: pos.get(`${i}:${lastAttempt.attempt}`)![1] });
  });

  return out;
}

/** The colour token for a harness's clips. */
export function harnessColor(stage: { harness?: string; role?: string }): string {
  if (stage.role === "ship") return "var(--h-router)";
  const name = (stage.harness ?? "").toLowerCase();
  // Whole words only: "copilot" contains "pi" but is not Pi.
  const words = name.split(/[^a-z0-9]+/);
  for (const known of ["codex", "claude", "amp", "pi", "cursor", "opencode"]) {
    if (words.includes(known)) return `var(--h-${known})`;
  }
  let h = 0;
  for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return `var(--h-other-${(h % 4) + 1})`;
}
