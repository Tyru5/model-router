import { useEffect, useMemo, useRef, useState } from "react";
import type { RunDto, StageConfig } from "../api/types";
import { FORECAST, harnessColor, layoutRun, timeTicks, type Axis, type Clip } from "../lanes";
import { formatDuration, type Cell } from "../runStatus";
import { harnessLogo, modelLogo, ProviderLogo } from "./ProviderLogo";

const LANE_H = 50;
const OFF_H = 30;
const SUB_H = 34;

export interface LaneSelection {
  stage: number;
  /** Attempt index, or -1 for the stage as a whole. */
  attempt: number;
}

interface LanesProps {
  run: RunDto;
  cells: Cell[];
  axis: Axis;
  live: boolean;
  waiting: boolean;
  selected: LaneSelection;
  onSelect: (sel: LaneSelection) => void;
  onHandoff: (stage: number) => void;
  /** Bump to replay the run from the start. */
  replayKey: number;
  /** Median ms per stage from past runs, for forecast clips while live. */
  forecast?: (number | null)[];
}

const STATUS_WORD: Partial<Record<Cell, string>> = {
  next: "waiting",
  off: "off",
  stopped: "cancelled",
};

export function Lanes({ run, cells, axis, live, waiting, selected, onSelect, onHandoff, replayKey, forecast }: LanesProps) {
  const [now, setNow] = useState(() => Date.now());
  const [cut, setCut] = useState<number | null>(null);
  const ticksRef = useRef<HTMLDivElement>(null);
  const [trackW, setTrackW] = useState(600);

  // About one label per 72px keeps the ruler readable in a narrow window.
  useEffect(() => {
    const el = ticksRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setTrackW(el.getBoundingClientRect().width));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const maxTicks = Math.max(1, Math.floor(trackW / 72));

  // A live run grows every second; a finished one never re-lays out.
  useEffect(() => {
    if (!live && !waiting) return;
    // Catch up first: a run opened a while ago and then retried must not draw from its mount time.
    setNow(Date.now());
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [live, waiting]);

  const layout = useMemo(
    () => layoutRun(run, { axis, nowMs: now, live, waiting, maxTicks, forecast }),
    [run, axis, now, live, waiting, maxTicks, forecast],
  );

  // Replay: sweep the cut from the start to the end over about three seconds.
  const replayRaf = useRef(0);

  // A cut is a fraction of one axis; it means nothing on the other. Stop any replay too.
  // (Declared before the replay effect, so Replay's own switch to Time still sweeps.)
  useEffect(() => {
    cancelAnimationFrame(replayRaf.current);
    setCut(null);
  }, [axis]);
  useEffect(() => {
    if (!replayKey) return;
    const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduce) return;
    // Sweep to now, not into the forecast.
    const end = layout.now ?? Math.max(...layout.clips.filter((c) => c.kind !== "forecast").map((c) => c.end), 0.01);
    const t0 = performance.now();
    const step = (ts: number) => {
      const k = Math.min(1, (ts - t0) / 3000);
      setCut(k * end);
      if (k < 1) replayRaf.current = requestAnimationFrame(step);
      else setCut(null);
    };
    replayRaf.current = requestAnimationFrame(step);
    return () => cancelAnimationFrame(replayRaf.current);
  }, [replayKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const stages = run.workflow.stages;
  const rows = stages.map((s, i) => {
    const fan = run.stages[i]?.fan_out?.candidates ?? [];
    return { stage: s, i, off: cells[i] === "off", fan: fan.length > 1 ? fan : [] };
  });
  const tops: number[] = [];
  let y = 0;
  for (const r of rows) {
    tops.push(y);
    y += (r.off ? OFF_H : LANE_H) + r.fan.length * SUB_H;
  }
  const height = y;
  const laneMid = (i: number) => tops[i] + (rows[i].off ? OFF_H : LANE_H) / 2;
  const frontier = layout.now ?? Math.max(0, ...layout.clips.map((c) => c.end));

  const scrub = (e: React.PointerEvent) => {
    if (axis !== "time") return;
    const el = ticksRef.current;
    if (!el) return;
    const move = (ev: PointerEvent | React.PointerEvent) => {
      const r = el.getBoundingClientRect();
      setCut(Math.max(0, Math.min(1, (ev.clientX - r.left) / r.width)));
    };
    // The user's drag wins over a running replay.
    cancelAnimationFrame(replayRaf.current);
    // Capture keeps move/up events here even when the pointer leaves the window.
    el.setPointerCapture(e.pointerId);
    move(e);
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
      el.removeEventListener("lostpointercapture", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
    el.addEventListener("lostpointercapture", up);
  };

  const visible = (c: Clip): Clip | null => {
    if (cut === null) return c;
    if (c.start > cut || c.kind === "forecast") return null;
    return { ...c, end: Math.min(c.end, cut), kind: c.end > cut && c.kind !== "waiting" ? "running" : c.kind };
  };

  return (
    <div className="mr-lanes" role="group" aria-label="Stages over time">
      <div className="mr-lanes-ruler">
        <div className="mr-lanes-corner">
          {cut !== null ? (
            <button
              type="button"
              className="mr-link"
              onClick={() => {
                cancelAnimationFrame(replayRaf.current);
                setCut(null);
              }}
            >
              Back to {live ? "now" : "the end"}
            </button>
          ) : (
            <span title={layout.forecastMs ? "Elapsed, and the expected total from past runs" : undefined}>
              {axis === "time" ? formatDuration(layout.spanMs) : "Token spend"}
              {axis === "time" && layout.forecastMs !== null && <em> of ~{formatDuration(layout.forecastMs)}</em>}
            </span>
          )}
        </div>
        <div
          className={`mr-lanes-ticks ${axis === "time" ? "is-scrub" : ""}`}
          ref={ticksRef}
          onPointerDown={scrub}
          title={axis === "time" ? "Drag to scrub through the run" : undefined}
        >
          {layout.ticks.map((t) => (
            <span key={t.label} style={{ left: `${t.x * 100}%` }}>
              {t.label}
            </span>
          ))}
        </div>
      </div>

      <div className="mr-lanes-body" style={{ height }}>
        {rows.map(({ stage, i, off, fan }) => {
          const attempts = run.stages[i]?.attempts.length ?? 0;
          const laneSelected = selected.stage === i;
          const color = harnessColor(stage);
          const clips = layout.clips.filter((c) => c.stage === i).map(visible).filter((c): c is Clip => !!c);
          const word = STATUS_WORD[cells[i]];
          return (
            <div key={stage.id} className="mr-lane-group" style={{ top: tops[i] }}>
              <div className={`mr-lane ${off ? "is-off" : ""} ${laneSelected ? "is-on" : ""}`} style={{ height: off ? OFF_H : LANE_H }}>
                <button
                  type="button"
                  className="mr-lane-label"
                  onClick={() => onSelect({ stage: i, attempt: attempts ? attempts - 1 : -1 })}
                >
                  <b>
                    <i className="mr-swatch" style={{ background: off ? "var(--faint)" : color }} />
                    {stage.name}
                    {attempts > 1 && <span className="mr-lane-count">×{attempts}</span>}
                  </b>
                  {!off && (
                    <small>
                      {stage.role !== "ship" && <StageLogo harness={stage.harness} model={stage.model} provider={stage.provider} />}
                      {stage.role === "ship" ? "router · new branch" : `${stage.harness} · ${stage.model}`}
                    </small>
                  )}
                </button>
                <div className="mr-lane-track">
                  {clips.map((c) => {
                    if (c.attempt === FORECAST) {
                      return (
                        <span
                          key={`${c.stage}:forecast`}
                          className="mr-clip is-forecast"
                          style={{ left: `${c.start * 100}%`, width: `max(${(c.end - c.start) * 100}%, 6px)`, ["--c" as string]: color }}
                          title={c.label ? `${stage.name}: usually takes ${c.label.slice(1)} with ${stage.harness} · ${stage.model}` : undefined}
                        >
                          <span>{c.label}</span>
                        </span>
                      );
                    }
                    const on = laneSelected && (selected.attempt === c.attempt || (c.kind === "waiting" && selected.attempt === -1));
                    return (
                      <button
                        type="button"
                        key={`${c.stage}:${c.attempt}`}
                        className={`mr-clip is-${c.kind} ${on ? "is-selected" : ""}`}
                        style={{
                          // A waiting clip ends at now: its minimum width grows leftwards so "needs you" stays on the track.
                          left:
                            c.kind === "waiting"
                              ? `clamp(0px, calc(${c.end * 100}% - 84px), ${c.start * 100}%)`
                              : `${c.start * 100}%`,
                          width: `max(${(c.end - c.start) * 100}%, ${c.kind === "waiting" ? 84 : 6}px)`,
                          ["--c" as string]: color,
                        }}
                        onClick={() => onSelect({ stage: i, attempt: c.attempt })}
                        title={`${stage.name}${c.detail ? `, ${c.detail}` : ""}: ${c.label}`}
                      >
                        <span>{c.label}</span>
                        {c.detail && <small>{c.detail}</small>}
                      </button>
                    );
                  })}
                  {clips.length === 0 && word && (
                    <span className="mr-lane-ghost" style={{ left: `${Math.min(frontier, 0.9) * 100}%` }}>
                      {word}
                    </span>
                  )}
                </div>
              </div>
              {fan.map((cand) => {
                const picked = run.stages[i]?.fan_out?.selection?.candidate === cand.id;
                const span = clips.filter((c) => c.kind !== "waiting");
                const start = span.length ? Math.min(...span.map((c) => c.start)) : null;
                const end = span.length ? Math.max(...span.map((c) => c.end)) : null;
                return (
                  <div key={cand.id} className="mr-lane is-sub" style={{ height: SUB_H }}>
                    <span className="mr-lane-label">
                      <small>
                        <StageLogo harness={cand.harness} model={cand.model} />
                        {cand.harness} · {cand.model}
                      </small>
                    </span>
                    <div className="mr-lane-track">
                      {start !== null && end !== null && (
                        <span
                          className={`mr-clip is-candidate ${picked ? "is-picked" : ""}`}
                          style={{ left: `${start * 100}%`, width: `max(${(end - start) * 100}%, 6px)`, ["--c" as string]: harnessColor(cand) }}
                        >
                          <span>{picked ? "kept" : cand.status}</span>
                        </span>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          );
        })}

        <div className="mr-lanes-overlay">
          <svg width="100%" height={height} aria-hidden="true">
            {layout.edges
              .filter((e) => cut === null || e.x2 <= cut)
              .map((e, k) => {
                const y1 = laneMid(e.fromStage) - 10;
                const y2 = laneMid(e.toStage) + 12;
                return (
                  <EdgePath key={k} x1={e.x1} x2={e.x2} y1={y1} y2={y2} />
                );
              })}
          </svg>
          {layout.notches
            .filter((n) => cut === null || n.x <= cut)
            .map((n) => (
              <button
                type="button"
                key={n.stage}
                className={`mr-notch ${selected.stage === n.stage && selected.attempt === -2 ? "is-selected" : ""}`}
                style={{ left: `${n.x * 100}%`, top: laneMid(n.stage) }}
                onClick={() => onHandoff(n.stage)}
                title={`What ${stages[n.stage].name} handed over`}
                aria-label={`What ${stages[n.stage].name} handed over`}
              />
            ))}
          {(cut ?? layout.now) !== null && (
            <span className={`mr-playhead ${cut !== null ? "is-scrub" : ""}`} style={{ left: `${(cut ?? layout.now!) * 100}%` }} />
          )}
        </div>
      </div>
    </div>
  );
}

/** A repair edge: out of the sending clip's end, curving up into the clip it started. */
function EdgePath({ x1, x2, y1, y2 }: { x1: number; x2: number; y1: number; y2: number }) {
  // Percent x in an SVG path isn't allowed, so measure the overlay width.
  const ref = useRef<SVGPathElement>(null);
  const [w, setW] = useState(0);
  useEffect(() => {
    const svg = ref.current?.ownerSVGElement;
    if (!svg) return;
    const ro = new ResizeObserver(() => setW(svg.getBoundingClientRect().width));
    ro.observe(svg);
    return () => ro.disconnect();
  }, []);
  const a = x1 * w;
  const b = x2 * w;
  const bend = Math.max(18, Math.abs(b - a) / 2);
  const d = `M ${a} ${y1} C ${a + bend} ${y1}, ${b - bend} ${y2}, ${b} ${y2}`;
  return (
    <>
      <path ref={ref} d={d} className="mr-edge-line" />
      <path d={`M ${b - 6} ${y2 - 4} L ${b} ${y2} L ${b - 6} ${y2 + 4}`} className="mr-edge-line" />
    </>
  );
}

export interface StageForecast {
  /** Median ms of past runs with this stage's role, harness, and model. */
  medianMs: number | null;
  runs: number;
  successRate: number | null;
}

/**
 * The run before it starts: each enabled stage as a forecast clip laid end
 * to end from past runs, so the user sees which stage will take longest and
 * roughly when the run ends. A stage with no history gets a placeholder.
 */
export function ForecastLanes({ stages, forecast }: { stages: StageConfig[]; forecast: StageForecast[] }) {
  const ticksRef = useRef<HTMLDivElement>(null);
  const [trackW, setTrackW] = useState(600);
  useEffect(() => {
    const el = ticksRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setTrackW(el.getBoundingClientRect().width));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const on = stages.map((s) => s.enabled !== false);
  // Ship (the router commits after you confirm) and checks-only stages run no
  // harness, so stats never record them: they get a label, not "new".
  const ship = stages.map((s) => s.role === "ship" || s.execution === "checks-only");
  const has = (f?: StageForecast) => f?.medianMs != null;
  const known = forecast.filter((f, i) => on[i] && has(f));
  const totalMs = known.reduce((n, f) => n + (f.medianMs ?? 0), 0);
  const unknown = stages.filter((_, i) => on[i] && !ship[i] && !has(forecast[i])).length;
  const shipSlots = stages.filter((_, i) => on[i] && ship[i] && !has(forecast[i])).length;
  // A stage with no history still takes a slot: half the average known stage.
  const slot = known.length ? totalMs / Math.max(known.length, 1) / 2 : 1000;
  const scale = (totalMs + (unknown + shipSlots) * slot) * 1.04 || 1;
  const ticks = known.length ? timeTicks(scale, Math.floor(trackW / 72)) : [];

  let at = 0;
  return (
    <div className="mr-lanes is-forecast" role="group" aria-label="Expected stage durations">
      <div className="mr-lanes-ruler">
        <div className="mr-lanes-corner">
          {known.length ? (
            <span title="Sum of each stage's median duration in this project's past runs">
              ~{formatDuration(totalMs)}
              {unknown > 0 && <em> + {unknown} new</em>}
            </span>
          ) : (
            <span>No past runs yet</span>
          )}
        </div>
        <div className="mr-lanes-ticks" ref={ticksRef}>
          {ticks.map((t) => (
            <span key={t.label} style={{ left: `${t.x * 100}%` }}>
              {t.label}
            </span>
          ))}
        </div>
      </div>
      {stages.map((stage, i) => {
        const f = forecast[i];
        const color = harnessColor(stage);
        if (!on[i]) {
          return (
            <div key={stage.id} className="mr-lane is-off" style={{ height: OFF_H }}>
              <span className="mr-lane-label">
                <b>
                  <i className="mr-swatch" style={{ background: "var(--faint)" }} />
                  {stage.name}
                </b>
              </span>
              <div className="mr-lane-track">
                <span className="mr-lane-ghost" style={{ left: `${(at / scale) * 100}%` }}>
                  off
                </span>
              </div>
            </div>
          );
        }
        const len = f?.medianMs ?? slot;
        const start = at / scale;
        at += len;
        const tip = has(f)
          ? `${f.runs} past run${f.runs === 1 ? "" : "s"}, median ${formatDuration(f.medianMs!)}${
              f.successRate != null ? `, ${Math.round(f.successRate * 100)}% passed` : ""
            }`
          : ship[i]
            ? stage.role === "ship"
              ? "Ship commits on a new branch after you confirm"
              : "The router runs this stage's checks; no model"
            : `No past runs of ${stage.harness} · ${stage.model} for this stage`;
        return (
          <div key={stage.id} className="mr-lane" style={{ height: LANE_H }}>
            <span className="mr-lane-label">
              <b>
                <i className="mr-swatch" style={{ background: color }} />
                {stage.name}
              </b>
              <small>
                {stage.role !== "ship" && <StageLogo harness={stage.harness} model={stage.model} provider={stage.provider} />}
                {stage.role === "ship" ? "router · new branch" : `${stage.harness} · ${stage.model}`}
              </small>
            </span>
            <div className="mr-lane-track">
              <span
                className={`mr-clip is-forecast ${has(f) ? "" : "is-unknown"}`}
                style={{
                  // An 84px label clip grows leftwards from its end so the last one stays on the track.
                  left: has(f) ? `${start * 100}%` : `clamp(0px, calc(${(at / scale) * 100}% - 84px), ${start * 100}%)`,
                  width: `max(${(len / scale) * 100}%, ${has(f) ? 6 : 84}px)`,
                  ["--c" as string]: color,
                }}
                title={tip}
              >
                <span>{has(f) ? `~${formatDuration(f!.medianMs!)}` : ship[i] ? (stage.role === "ship" ? "you confirm" : "checks") : "new"}</span>
              </span>
            </div>
          </div>
        );
      })}
    </div>
  );
}

/** The model's lab logo, or the harness maker's when the stage uses the harness default. */
function StageLogo({ harness, model, provider }: { harness: string; model: string; provider?: string | null }) {
  const logo = model ? modelLogo(model, provider ?? "") : harnessLogo(harness);
  return <ProviderLogo logo={logo} name={model || harness} size={12} />;
}
