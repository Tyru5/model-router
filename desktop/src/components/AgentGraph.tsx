// The run as a live flow graph, after zoetrope (MIT, github.com/furkankly/zoetrope):
// a card per agent (stage or fan-out candidate attempt) with its status,
// current tool, and tool count, edges that move into the agent working now,
// tool chips under each card, and a timeline that scrubs the whole graph back
// to any point in the replay.
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Pause, Play, Radio, SkipBack, SkipForward } from "lucide-react";
import type { ActivityAttemptDto, RunDto, StageConfig, StageStateDto } from "../api/types";
import { parseActivity, statusAt, toolAt, toolGroups, type Activity, type Agent, type AgentStatus } from "../activity";
import { harnessColor, shortTokens } from "../lanes";
import type { Cell } from "../runStatus";
import { harnessLogo, modelLogo, ProviderLogo } from "./ProviderLogo";

/** Card width bounds; cards share the canvas width between them. */
const CARD_MIN = 150;
const CARD_MAX = 236;
const CARD_H = 112;
const CHIPS_H = 28;
const GAP_X = 32;
const GAP_Y = 18;
const PAD = 20;
/** A full replay takes about this long, however long the run was. */
const REPLAY_MS = 8000;

type Status = AgentStatus | "waiting" | "off" | "skipped";

const STATUS_WORD: Record<Status, string> = {
  running: "working",
  done: "done",
  failed: "failed",
  stopped: "stopped",
  waiting: "waiting",
  off: "off",
  skipped: "skipped",
};

const CHIP_MARK = { pending: "…", ok: "✓", err: "✗", unknown: "·" } as const;

function cellStatus(cell: Cell | undefined): Status {
  switch (cell) {
    case "off":
      return "off";
    case "failed":
      return "failed";
    case "stopped":
      return "stopped";
    case "done":
    case "gate":
      return "done";
    case "running":
    case "live":
      return "running";
    default:
      return "waiting";
  }
}

/**
 * Each stage's direct dependencies, as `graph::edges` has them: its `after`
 * stages when any stage sets `after`, else the stage before it; and a fan-out
 * stage's judge for every stage that runs after the fan-out.
 */
function dependencies(stages: StageConfig[]): number[][] {
  const graph = stages.some((s) => s.after?.length);
  const deps = stages.map((s, i) =>
    graph
      ? (s.after ?? []).map((id) => stages.findIndex((d) => d.id === id)).filter((d) => d >= 0)
      : i > 0
        ? [i - 1]
        : [],
  );
  // `graph::edges` adds these only to a dependency graph; a list already runs in order.
  if (!graph) return deps;
  stages.forEach((fan, f) => {
    const judgeId = fan.enabled !== false ? fan.fan_out?.judge : undefined;
    if (!judgeId || judgeId === "auto") return;
    const j = stages.findIndex((s) => s.id === judgeId && s.enabled !== false && s.id !== fan.id);
    if (j < 0) return;
    deps.forEach((d, i) => {
      if (i !== j && i !== f && d.includes(f) && !d.includes(j)) d.push(j);
    });
  });
  return deps;
}

function tokensOf(agent: Agent): number {
  const u = agent.usage;
  return u ? (u.input_tokens ?? 0) + (u.output_tokens ?? 0) : 0;
}

interface Props {
  run: RunDto;
  cells: Cell[];
  /** Null while the first read is in flight. */
  attempts: ActivityAttemptDto[] | null;
  error: string | null;
  live: boolean;
  /** Lanes selection: stage index and attempt index (0-based, -1 for the stage). */
  selected: { stage: number; attempt: number };
  onSelect: (stage: number, attempt: number) => void;
}

/** A replay position as an agent and what is there (`Agent.ids`), with its offset as a fallback. */
interface Anchor {
  key: string;
  id: string;
  off: number;
}

interface Placed {
  key: string;
  stage: number;
  agent: Agent | null;
  status: Status;
  x: number;
  y: number;
}

export function AgentGraph({ run, cells, attempts, error, live, selected, onSelect }: Props) {
  const stages = run.workflow.stages;
  const activity: Activity = useMemo(() => parseActivity(attempts ?? [], live), [attempts, live]);
  const end = Math.max(0, activity.events - 1);
  // A paused playhead holds its line within an agent, so a live refresh that
  // grows an earlier attempt, or rolls its log tail, doesn't move it. A line
  // that has left the tail falls back to its offset.
  const anchorOf = (pos: number): Anchor | null => {
    const agent = activity.agents.filter((a) => a.first <= pos).at(-1);
    if (!agent) return null;
    const off = Math.min(pos, agent.last) - agent.first;
    return { key: agent.key, id: agent.ids[off] ?? "", off };
  };
  const posOf = (anchor: Anchor | null): number => {
    const agent = anchor && activity.agents.find((a) => a.key === anchor.key);
    if (!agent) return 0;
    const off = agent.ids.indexOf(anchor!.id);
    return agent.first + (off >= 0 ? off : Math.min(anchor!.off, agent.last - agent.first));
  };
  const [follow, setFollow] = useState(true);
  const [parked, setParked] = useState<Anchor | null>(null);
  const [playing, setPlaying] = useState(false);
  const cut = follow ? end : Math.min(posOf(parked), end);
  const atEdge = cut >= end;
  // Playback reads the latest refresh, not the one it started with.
  const latest = useRef({ end, anchorOf, posOf });
  latest.current = { end, anchorOf, posOf };

  // Playback paces the playhead forward and pins it to the edge when it gets there.
  const raf = useRef(0);
  useEffect(() => {
    if (!playing) return;
    let last = performance.now();
    // Playback steps forward from where its anchor is now, so lines an
    // earlier attempt gains meanwhile don't pull it back.
    let anchor = latest.current.anchorOf(cut);
    let carry = 0;
    const span = Math.max(1, end);
    const step = (now: number) => {
      carry += ((now - last) / REPLAY_MS) * span;
      last = now;
      const ahead = Math.floor(carry);
      if (ahead > 0) {
        carry -= ahead;
        const pos = latest.current.posOf(anchor) + ahead;
        if (pos >= latest.current.end) {
          setPlaying(false);
          setFollow(true);
          return;
        }
        anchor = latest.current.anchorOf(pos);
        setParked(anchor);
      }
      raf.current = requestAnimationFrame(step);
    };
    raf.current = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf.current);
  }, [playing]); // eslint-disable-line react-hooks/exhaustive-deps

  const seek = (to: number) => {
    setPlaying(false);
    if (to >= end) {
      setFollow(true);
    } else {
      setFollow(false);
      setParked(anchorOf(Math.max(0, to)));
    }
  };
  const play = () => {
    if (playing) {
      setPlaying(false);
      return;
    }
    // One position has nothing to play through.
    if (end <= 0) return;
    setParked(anchorOf(atEdge ? 0 : cut));
    setFollow(false);
    setPlaying(true);
  };
  // Agent starts are the timeline's eras: `[` and `]` step between them.
  const starts = activity.agents.map((a) => a.first);
  const prevEra = () => seek([...starts].reverse().find((s) => s < cut) ?? 0);
  const nextEra = () => seek(starts.find((s) => s > cut) ?? end);

  const visible = activity.agents.filter((a) => a.first <= cut);

  const canvasRef = useRef<HTMLDivElement>(null);
  const [canvasW, setCanvasW] = useState(900);
  const hasCanvas = activity.events > 0;
  useEffect(() => {
    const el = canvasRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setCanvasW(el.clientWidth));
    ro.observe(el);
    return () => ro.disconnect();
  }, [hasCanvas]);

  // One column per stage that runs (or ran), its agents in the order they started.
  const columns = stages
    .map((s, i) => ({ stage: i, agents: visible.filter((a) => a.stage === i) }))
    .filter((c) => c.agents.length || stages[c.stage].enabled !== false);
  const n = Math.max(1, columns.length);
  const cardW = Math.floor(Math.min(CARD_MAX, Math.max(CARD_MIN, (canvasW - PAD * 2 - GAP_X * (n - 1)) / n)));
  const placed: Placed[] = columns.flatMap((col, ci): Placed[] => {
    const x = PAD + ci * (cardW + GAP_X);
    if (!col.agents.length) {
      const state = run.stages[col.stage];
      // A stage reused by a fork was done before this run started anything.
      const status: Status = state?.inherited
        ? cellStatus(cells[col.stage])
        : !atEdge
          ? "waiting"
          : state?.status === "skipped"
            ? "skipped"
            : cellStatus(cells[col.stage]);
      return [{ key: `ghost-${col.stage}`, stage: col.stage, agent: null, status, x, y: PAD }];
    }
    return col.agents.map((agent, ri) => ({
      key: agent.key,
      stage: col.stage,
      agent,
      status: statusAt(agent, cut),
      x,
      y: PAD + ri * (CARD_H + CHIPS_H + GAP_Y),
    }));
  });
  const width = PAD * 2 + n * (cardW + GAP_X) - GAP_X;
  const height = Math.max(...placed.map((p) => p.y + CARD_H + CHIPS_H), CARD_H) + PAD;

  // Edges run from each dependency into every attempt of the stage, from the
  // dependency's latest attempt (or each candidate's latest attempt) that
  // started before it: a later repair attempt didn't feed it. A dependency
  // with no column (off, never run) passes on its own dependencies.
  const deps = useMemo(() => dependencies(stages), [stages]);
  const shown = new Set(columns.map((c) => c.stage));
  const feeding = (stage: number, seen = new Set<number>()): number[] =>
    deps[stage].flatMap((d) => (seen.has(d) ? [] : (seen.add(d), shown.has(d) ? [d] : feeding(d, seen))));
  const edges = columns.flatMap((col) => {
    const sourcesOf = feeding(col.stage);
    return placed
      .filter((p) => p.stage === col.stage)
      .flatMap((to) => {
        const toFirst = to.agent?.first ?? Infinity;
        return sourcesOf.flatMap((dep) => {
          const from = placed.filter((p) => p.stage === dep);
          // A ghost feeds it only for a stage with no attempt at all: one
          // whose attempts are all later (a repair first ran it) hadn't run.
          const before = from.filter((p) =>
            p.agent ? p.agent.first < toFirst : !activity.agents.some((a) => a.stage === dep),
          );
          const latest = new Map<string, Placed>();
          for (const p of before) latest.set(p.agent?.candidate ?? "", p);
          const sources = before.some((p) => p.agent?.candidate)
            ? [...latest.entries()].filter(([c]) => c).map(([, p]) => p)
            : // No attempt of it started first (a stage a repair first ran
              // after this one): nothing fed this one.
              before.slice(-1);
          return sources.map((src) => {
            const x1 = src.x + cardW;
            const y1 = src.y + CARD_H / 2;
            const x2 = to.x;
            const y2 = to.y + CARD_H / 2;
            const mid = (x1 + x2) / 2;
            return {
              key: `${src.key}->${to.key}`,
              // A dependency in a later column (a graph workflow can list one) drops straight down.
              d:
                x2 > x1
                  ? `M${x1},${y1} C${mid},${y1} ${mid},${y2} ${x2},${y2}`
                  : `M${src.x + cardW / 2},${src.y + CARD_H} L${to.x + cardW / 2},${to.y}`,
              state: to.status === "running" ? "is-moving" : to.agent ? "is-done" : "is-idle",
            };
          });
        });
      });
  });

  // A clicked card stays selected while the lanes still show what it sent them.
  const [picked, setPicked] = useState<{ key: string; stage: number; attempt: number } | null>(null);
  const pickedAgent =
    picked && picked.stage === selected.stage && picked.attempt === selected.attempt
      ? visible.find((a) => a.key === picked.key)
      : undefined;
  const selectedAgent =
    pickedAgent ??
    visible.filter((a) => !a.candidate && a.stage === selected.stage && a.number === selected.attempt + 1).at(-1) ??
    null;
  const pick = (p: Placed) => {
    // A candidate has no lane clip of its own: the lanes select its stage.
    const attempt = p.agent && !p.agent.candidate ? p.agent.number - 1 : -1;
    setPicked(p.agent ? { key: p.agent.key, stage: p.stage, attempt } : null);
    onSelect(p.stage, attempt);
  };

  // Follow camera: keep the agent that's working in view.
  const working = placed.filter((p) => p.status === "running").at(-1)?.key ?? null;
  useEffect(() => {
    if (!working) return;
    canvasRef.current
      ?.querySelector<HTMLElement>(`[data-key="${CSS.escape(working)}"]`)
      ?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "smooth" });
  }, [working]);

  // Picking a clip in the lanes brings its card into view.
  const selectedKey = selectedAgent?.key;
  useEffect(() => {
    if (!selectedKey) return;
    canvasRef.current
      ?.querySelector<HTMLElement>(`[data-key="${CSS.escape(selectedKey)}"]`)
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [selectedKey]);

  const onKey = (e: KeyboardEvent) => {
    // The timeline's own range input keeps its arrows; the replay keys still work there.
    const range = e.target instanceof HTMLInputElement && e.target.type === "range";
    if (e.target instanceof HTMLInputElement && !range) return;
    // Modified keys stay the browser's and the OS's (Ctrl+G, Cmd+[).
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    // Space plays from the graph and the timeline; a focused card or button keeps it.
    if (e.key === " ") {
      if (e.target !== e.currentTarget && !range) return;
      play();
    }
    else if (e.key === "[") prevEra();
    else if (e.key === "]") nextEra();
    else if (e.key === "g" || e.key === "End") seek(end);
    else return;
    e.preventDefault();
  };

  // Live means following the end, not just sitting there: a parked playhead
  // whose line left the tail can land on the end and would stay behind.
  const badge = playing ? "▶ PLAY" : !follow ? "⏸ PAST" : live ? "● LIVE" : "■ END";
  const toolCount = activity.toolMarks.filter((m) => m <= cut).length;

  if (error && !attempts) {
    return <div className="mr-term-placeholder">Couldn't read this run's activity: {error}</div>;
  }
  if (!attempts) return <div className="mr-term-placeholder" aria-busy="true" />;
  if (!activity.events) {
    return (
      <div className="mr-term-placeholder">
        {error
          ? `Couldn't refresh this run's activity: ${error}`
          : live
            ? "Waiting for the first agent to start…"
            : "This run recorded no agent attempts, so there's no activity to draw."}
      </div>
    );
  }

  return (
    <div className="mr-graph" tabIndex={0} onKeyDown={onKey} aria-label="Agent activity graph">
      {error && <div className="mr-term-error">Couldn't refresh this run's activity: {error}</div>}
      <div className="mr-graph-main">
        <div className="mr-graph-canvas" ref={canvasRef}>
          <div style={{ position: "relative", width, height }}>
            <svg className="mr-graph-edges" width={width} height={height} aria-hidden="true">
              {edges.map((e) => (
                <path key={e.key} d={e.d} className={e.state} />
              ))}
            </svg>
            {placed.map((p) => (
              <AgentCard
                key={p.key}
                place={p}
                width={cardW}
                stage={stages[p.stage]}
                stageState={run.stages[p.stage]}
                cut={cut}
                selected={!!p.agent && p.agent === selectedAgent}
                onSelect={() => pick(p)}
              />
            ))}
          </div>
        </div>
        {selectedAgent && <AgentDetail key={selectedAgent.key} agent={selectedAgent} stage={stages[selectedAgent.stage]} cut={cut} follow={follow} />}
      </div>

      <div className="mr-graph-transport">
        <span className={`mr-graph-badge${follow && live && !playing ? " is-live" : ""}`}>{badge}</span>
        <button type="button" className="mr-icon-btn" onClick={prevEra} title="Previous agent ( [ )" aria-label="Previous agent">
          <SkipBack size={14} />
        </button>
        <button type="button" className="mr-icon-btn" onClick={play} disabled={end <= 0} title="Play or pause (Space)" aria-label={playing ? "Pause" : "Play"}>
          {playing ? <Pause size={14} /> : <Play size={14} />}
        </button>
        <button type="button" className="mr-icon-btn" onClick={nextEra} title="Next agent ( ] )" aria-label="Next agent">
          <SkipForward size={14} />
        </button>
        <Scrubber activity={activity} cut={cut} onSeek={seek} />
        <button
          type="button"
          className="mr-btn is-ghost is-small"
          onClick={() => seek(end)}
          disabled={follow && !playing}
          title={live ? "Jump to now (g)" : "Jump to the end (g)"}
        >
          <Radio size={13} /> {live ? "Live" : "End"}
        </button>
        <span className="mr-faint mr-num" style={{ fontSize: 12 }}>
          {visible.length} {visible.length === 1 ? "agent" : "agents"} · {toolCount} {toolCount === 1 ? "tool" : "tools"}
        </span>
      </div>
    </div>
  );
}

function AgentCard({
  place,
  width,
  stage,
  stageState,
  cut,
  selected,
  onSelect,
}: {
  place: Placed;
  width: number;
  stage: StageConfig;
  stageState?: StageStateDto;
  cut: number;
  selected: boolean;
  onSelect: () => void;
}) {
  const { agent, status } = place;
  const harness = agent?.harness ?? stage.harness;
  const model = agent?.model ?? stage.model;
  const pending = agent?.tools.filter((t) => t.at <= cut && toolAt(t, agent, cut) === "pending").at(-1);
  const tools = agent ? agent.tools.filter((t) => t.at <= cut).length : 0;
  // A checks-only stage says nothing: its last call says what it did.
  const lastCall = agent?.tools.filter((t) => t.at <= cut).at(-1);
  // What it last said; plain output lines only when it says nothing else (a text harness).
  const said = agent?.steps.filter((s) => s.at <= cut && s.kind !== "tool" && !s.cont && s.text.trim()) ?? [];
  const lastWords = said.filter((s) => s.kind !== "note").at(-1) ?? said.at(-1);
  const tokens = agent && cut >= agent.last ? tokensOf(agent) : 0;
  const chips = agent ? toolGroups(agent, cut).slice(0, 3) : [];
  // Ship and checks-only stages launch no harness: no vendor logo.
  const router = stage.role === "ship" || stage.execution === "checks-only";
  const logo = model ? modelLogo(model, (agent ? agent.provider : stage.provider) ?? "") : harnessLogo(harness);

  return (
    <div className="mr-graph-slot" style={{ left: place.x, top: place.y, width }} data-key={place.key}>
      <button
        type="button"
        className={`mr-graph-card is-${status}${selected ? " is-selected" : ""}${agent ? "" : " is-ghost"}`}
        style={{ height: CARD_H, ["--accent" as string]: harnessColor({ harness, role: stage.role }) }}
        onClick={onSelect}
        aria-pressed={selected}
      >
        <div className="mr-graph-card-head">
          {!router && <ProviderLogo logo={logo} name={model || harness} size={14} />}
          <b title={stage.name}>{stage.name}</b>
          <span className={`mr-graph-status is-${status}`}>{STATUS_WORD[status]}</span>
        </div>
        <div className="mr-graph-card-sub">
          {agent ? (agent.candidate ? `candidate ${agent.candidate} · ` : `attempt ${agent.number} · `) : ""}
          {stage.role === "ship" ? "router" : stage.execution === "checks-only" ? "router · checks" : `${harness} · ${model}`}
        </div>
        <div className={`mr-graph-card-now${pending ? " is-tool" : ""}`}>
          {pending
            ? `⚒ ${pending.name} ${pending.summary}`
            : // A harness ran but its output is gone: a surviving handoff or
              // checks aren't all it did.
              agent?.unread && (!router || (!lastWords && !lastCall))
              ? "No output kept"
              : lastWords
                ? lastWords.text.split("\n")[0]
                : lastCall
                  ? `${CHIP_MARK[toolAt(lastCall, agent!, cut)]} ${lastCall.name} ${lastCall.summary}`
                  : agent
                  ? status === "running"
                    ? "Starting…"
                    : "No output"
                  : ghostNote(status, stageState)}
        </div>
        <div className="mr-graph-card-stats mr-num">
          {agent && (
            <span>
              {tools} {tools === 1 ? "tool" : "tools"}
            </span>
          )}
          {tokens > 0 && <span>{shortTokens(tokens)} tok</span>}
        </div>
      </button>
      <div className="mr-graph-chips" style={{ height: CHIPS_H }}>
        {chips.map((c) => (
          <span key={c.name} className={`mr-graph-chip is-${c.state}`}>
            ⚒ {c.name}
            {c.count > 1 ? ` ×${c.count}` : ""} {CHIP_MARK[c.state]}
          </span>
        ))}
      </div>
    </div>
  );
}

/** Why a stage has no attempt to draw. */
function ghostNote(status: Status, state?: StageStateDto): string {
  switch (status) {
    case "skipped":
      return state?.skipped_reason ? `Skipped: ${state.skipped_reason}` : "Skipped";
    case "done":
      return state?.inherited ? "Reused from the run it was forked from" : "Done, with no attempt recorded";
    case "failed":
    case "stopped":
      return "Stopped before an attempt started";
    case "running":
      return "Starting…";
    default:
      return "Not started";
  }
}

function AgentDetail({ agent, stage, cut, follow }: { agent: Agent; stage: StageConfig; cut: number; follow: boolean }) {
  const steps = agent.steps.filter((s) => s.at <= cut);
  const bodyRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (follow && bodyRef.current) bodyRef.current.scrollTop = bodyRef.current.scrollHeight;
    // Follow this agent's own last visible line, not the playhead: a result
    // fills in its call's row without adding a step, and the tail can roll a
    // row out as one comes in, but another agent's output moves neither.
  }, [follow, steps.length, agent.ids[Math.min(cut, agent.last) - agent.first]]);
  return (
    <aside className="mr-graph-detail" aria-label={`${stage.name} activity`}>
      <div className="mr-graph-detail-head">
        <b>{agent.candidate ? `${stage.name} · ${agent.candidate}` : stage.name}</b>
        <span className="mr-faint">attempt {agent.number}</span>
      </div>
      <div className="mr-graph-detail-body" ref={bodyRef}>
        {agent.unread && (steps.length === 0 || (stage.role !== "ship" && stage.execution !== "checks-only")) ? (
          // A harness ran but its output is gone: checks that survive aren't all it did.
          <p className="mr-faint">No output kept for this attempt.</p>
        ) : (
          steps.length === 0 && <p className="mr-faint">Nothing yet.</p>
        )}
        {steps.map((s, i) => {
          if (s.kind === "tool" && s.tool != null) {
            const call = agent.tools[s.tool];
            const state = toolAt(call, agent, cut);
            return (
              <div key={i} className={`mr-graph-step is-tool is-${state}`}>
                <span className="mr-graph-step-icon">{CHIP_MARK[state]}</span>
                <div>
                  <code>{call.name}</code> {call.summary}
                  {call.end != null && call.end <= cut && call.result && <div className="mr-graph-step-result">{call.result}</div>}
                </div>
              </div>
            );
          }
          return (
            <div key={i} className={`mr-graph-step is-${s.kind}${s.cont ? " is-cont" : ""}`}>
              {s.text}
            </div>
          );
        })}
      </div>
    </aside>
  );
}

/** The timeline: one position per replayed line, over a sparkline of tool calls. */
function Scrubber({ activity, cut, onSeek }: { activity: Activity; cut: number; onSeek: (to: number) => void }) {
  const last = Math.max(0, activity.events - 1);
  // Drawing divides by it; the slider stops at the last real position.
  const end = Math.max(1, last);
  const buckets = 80;
  const counts = new Array<number>(buckets).fill(0);
  for (const m of activity.toolMarks) counts[Math.min(buckets - 1, Math.floor((m / end) * buckets))] += 1;
  const peak = Math.max(1, ...counts);
  const marks = activity.agents.map((a) => a.first / end);
  return (
    <div className="mr-graph-scrub">
      <svg viewBox={`0 0 ${buckets} 20`} preserveAspectRatio="none" aria-hidden="true">
        {counts.map((c, i) =>
          c ? <rect key={i} x={i + 0.15} y={20 - (c / peak) * 18} width={0.7} height={(c / peak) * 18} className={i / buckets <= cut / end ? "is-past" : undefined} /> : null,
        )}
      </svg>
      {marks.map((x, i) => (
        <i key={i} className="mr-graph-era" style={{ left: `${x * 100}%` }} />
      ))}
      <input
        type="range"
        min={0}
        max={last}
        value={Math.min(cut, last)}
        disabled={last <= 0}
        onChange={(e) => onSeek(Number(e.target.value))}
        aria-label="Timeline"
      />
    </div>
  );
}
