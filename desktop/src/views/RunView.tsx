import { useEffect, useMemo, useState, type ReactNode } from "react";
import {
  Check,
  GitBranch,
  GitFork,
  Pencil,
  Play,
  RotateCcw,
  SquareTerminal,
  Wrench,
  X,
} from "lucide-react";
import { transport } from "../api/transport";
import type { HandoffDto, RunDetailDto, RunDiffDto, StageConfig, StatsDto, StageStateDto } from "../api/types";
import { DiffViewer } from "../components/DiffViewer";
import { GhosttyTerminal } from "../components/GhosttyTerminal";
import { Lanes, type LaneSelection } from "../components/Lanes";
import { MarkdownView } from "../components/MarkdownView";
import { attemptTokens, harnessColor, runSpanMs, runTokens, shortTokens, stageMedianMs, type Axis } from "../lanes";
import { formatDuration, nextStage, runCells, SEP, stageLabel, type Cell, type Tint } from "../runStatus";
import { useAppStore } from "../store/useAppStore";

interface Action {
  label: string;
  icon?: ReactNode;
  onClick: () => void;
}

interface BannerModel {
  tint: Tint;
  title: string;
  body: string;
  primary?: Action;
  secondary: Action[];
}

function useBanner(detail: RunDetailDto, focusTerminal: () => void, editHandoff: () => void): BannerModel {
  const store = useAppStore();
  const { run } = detail;
  const stage = run.workflow.stages[run.cursor];
  const next = nextStage(run, run.cursor);
  const name = stage?.name ?? "This stage";
  const worktree = run.workspace !== run.project;
  const cancel: Action = { label: "Cancel run", onClick: () => void store.cancelRun() };

  if (run.status === "interactive" || detail.interactive_live || detail.has_detached_terminal) {
    const ready = detail.ready_handoff;
    // Finishing pauses for the handoff review, as every stage does.
    const after = next ? `review its handoff before ${next.name} starts` : "review its handoff to finish the run";
    return {
      tint: "teal",
      title: `${name} is waiting for you`,
      body: ready
        ? `${name} wrote its handoff. Choose Finish stage in the terminal and ${after}.`
        : detail.interactive_live
          ? `Work with ${stage ? stageLabel(stage) : "the agent"} in the terminal. When it writes its handoff, finish the stage and ${after}.`
          : detail.has_detached_terminal
            ? "The agent is still running in the background. Open the terminal to pick up where you left off."
            : `Open the terminal to start ${stage ? stageLabel(stage) : "the agent"}. When it writes its handoff, finish the stage and ${after}.`,
      // The worker still finishing the previous stage can't hand over yet.
      primary:
        detail.active && !detail.interactive_live && !detail.has_detached_terminal
          ? undefined
          : {
              label: detail.interactive_live ? "Go to terminal" : "Open terminal",
              icon: <SquareTerminal size={15} />,
              onClick: focusTerminal,
            },
      secondary: detail.active ? [cancel] : [],
    };
  }

  if (run.status === "awaiting_confirmation") {
    if (stage?.role === "ship") {
      return {
        tint: "warn",
        title: "Ship plan ready",
        body: "Review the exact commit, then confirm to commit it on a new branch.",
        primary: { label: "Review ship plan", icon: <GitBranch size={15} />, onClick: () => void store.openShipPlan() },
        secondary: [],
      };
    }
    return {
      tint: "warn",
      title: `${name} finished. Check its handoff.`,
      body: `${next ? `${next.name} runs next on ${stageLabel(next)}.` : "This was the last stage."} ${
        worktree ? "Nothing has touched your checkout yet." : "Edit the handoff first if something is off."
      }`,
      primary: {
        label: next ? `Continue to ${next.name}` : "Finish run",
        icon: <Check size={15} />,
        onClick: () => void store.confirmStage(),
      },
      secondary: stage?.role === "review" ? [] : [{ label: "Edit handoff", icon: <Pencil size={14} />, onClick: editHandoff }],
    };
  }

  if (detail.active) {
    return {
      tint: "water",
      title: `${name} is running`,
      body: `${stage ? stageLabel(stage) : "The agent"} is working. You'll get a notification when the run needs you.`,
      secondary: [cancel],
    };
  }

  if (run.status === "complete") {
    return {
      tint: "ok",
      title: "Finished",
      body: worktree
        ? "The changes are in a separate worktree. Apply them to your checkout when you're happy with them."
        : "The changes are in your checkout. Review them, or ship them on a new branch.",
      primary: worktree
        ? { label: "Apply to checkout", icon: <Check size={15} />, onClick: () => void store.openApplyPlan() }
        : { label: "Preview ship", icon: <GitBranch size={15} />, onClick: () => void store.openShipPlan() },
      secondary: worktree ? [{ label: "Preview ship", onClick: () => void store.openShipPlan() }] : [],
    };
  }

  const attempts = run.stages[run.cursor]?.attempts ?? [];
  const stageError = attempts[attempts.length - 1]?.error;
  const outcomeError = detail.last_outcome?.kind === "error" ? detail.last_outcome.message : null;
  const retry: Action = {
    label: `Retry ${name}`,
    icon: <RotateCcw size={15} />,
    onClick: () => void store.retryStage(false),
  };
  const recovery: Action[] = [
    ...(detail.has_session ? [{ label: "Retry in terminal", onClick: () => void store.retryStage(true) }] : []),
    ...(detail.repair_blocked
      ? [{ label: "Allow one more repair", icon: <Wrench size={14} />, onClick: () => void store.allowRepair() }]
      : []),
    ...(detail.has_session ? [{ label: "Take over", onClick: () => void store.takeOver() }] : []),
  ];

  if (run.status === "cancelled") {
    return {
      tint: "none",
      title: "Run cancelled",
      body: `Stopped during ${name}. Pick it up again from there, or take over in a terminal.`,
      primary: { ...retry, label: `Resume at ${name}`, icon: <Play size={15} /> },
      secondary: recovery,
    };
  }

  if (run.status === "failed" || run.status === "blocked") {
    return {
      tint: "red",
      title: run.status === "blocked" ? `${name} is blocked` : `${name} failed`,
      body: run.error ?? stageError ?? outcomeError ?? "Retry the stage, or take over in a terminal.",
      primary: retry,
      secondary: recovery,
    };
  }

  // The worker stopped before the run record changed (replay approval, a
  // lock, a crash): say why instead of looking merely paused.
  if (outcomeError) {
    return {
      tint: "red",
      title: `${name} couldn't continue`,
      body: outcomeError,
      primary: retry,
      secondary: recovery,
    };
  }

  return {
    tint: "none",
    title: "Paused",
    body: `${name} hasn't started. Resume the run to continue.`,
    primary: { label: `Start ${name}`, icon: <Play size={15} />, onClick: () => void store.retryStage(false) },
    secondary: [],
  };
}

function Banner({ model }: { model: BannerModel }) {
  return (
    <section className={`mr-banner is-${model.tint}`} aria-live="polite">
      <div>
        <h2>{model.title}</h2>
        <p>{model.body}</p>
      </div>
      <div className="mr-banner-actions">
        {model.secondary.map((a) => (
          <button key={a.label} type="button" className="mr-btn is-ghost" onClick={a.onClick}>
            {a.icon}
            {a.label}
          </button>
        ))}
        {model.primary && (
          <button
            type="button"
            className={`mr-btn ${model.tint === "teal" ? "is-teal" : model.tint === "warn" ? "is-warn" : "is-primary"}`}
            onClick={model.primary.onClick}
          >
            {model.primary.icon}
            {model.primary.label}
          </button>
        )}
      </div>
    </section>
  );
}

/** The handoff's lists as display lines, in `handoff::Handoff` field order. */
function handoffLists(h: HandoffDto): [string, string[]][] {
  return [
    ["Findings", (h.findings ?? []).map((f) => `${f.severity}: ${f.description}`)],
    ["Decisions", h.decisions ?? []],
    ["Files changed", h.files_changed ?? []],
    ["Tests", (h.tests ?? []).map((t) => `${t.status}: ${t.command}`)],
    ["Unresolved", h.unresolved ?? []],
    ["Suggested next steps", h.next_steps ?? []],
  ];
}

function HandoffBody({ handoff }: { handoff: HandoffDto }) {
  return (
    <>
      <MarkdownView content={handoff.summary || "_The handoff has no summary._"} />
      {handoffLists(handoff).map(([title, items]) =>
        items.length === 0 ? null : (
          <div key={title}>
            <h3 className="mr-section-title">{title}</h3>
            <ul className="mr-bullets">
              {items.map((item, i) => (
                <li key={i}>{item}</li>
              ))}
            </ul>
          </div>
        ),
      )}
    </>
  );
}

function explain(stage: StageConfig, cell: Cell, prev?: StageConfig): string {
  switch (cell) {
    case "done":
      return `${stage.name} finished and passed its result on.`;
    case "running":
      return `${stage.name} is running on ${stageLabel(stage)}.`;
    case "live":
      return `${stage.name} is running interactively. You and the agent share the terminal.`;
    case "gate":
      return `${stage.name} finished. The run waits for you before going on.`;
    case "failed":
      return `${stage.name} stopped with an error. Nothing after it has run.`;
    case "stopped":
      return `${stage.name} was cancelled.`;
    case "off":
      return `${stage.name} is off for this workflow. Turn it on in Workflows.`;
    default:
      if (stage.fan_out?.candidates.length)
        return `Starts after ${prev?.name ?? "the previous stage"}. Each model works on the same input and the router keeps the stronger result.`;
      return prev ? `Starts after ${prev.name}, on ${stageLabel(stage)}.` : `Runs first, on ${stageLabel(stage)}.`;
  }
}

function StageDetail({
  detail,
  index,
  editing,
  setEditing,
}: {
  detail: RunDetailDto;
  index: number;
  editing: boolean;
  setEditing: (v: boolean) => void;
}) {
  const { runHandoffs, editHandoff, forkRun } = useAppStore();
  const { run } = detail;
  const stage = run.workflow.stages[index];
  const state: StageStateDto | undefined = run.stages[index];
  const cell = runCells(run, detail.interactive_live)[index];
  const prev = run.workflow.stages.slice(0, index).reverse().find((s) => s.enabled !== false);
  const handoff =
    runHandoffs.find((h) => h.stage_id === stage.id)?.handoff ??
    state?.handoff ??
    (index === run.cursor ? detail.ready_handoff : null);
  const [draft, setDraft] = useState(handoff?.summary ?? "");
  const canEdit = cell === "gate" && index === run.cursor && stage.role !== "review" && stage.role !== "ship";
  const fan = state?.fan_out;
  const attempts = state?.attempts ?? [];
  const lastError = attempts[attempts.length - 1]?.error;

  useEffect(() => {
    if (editing) setDraft(handoff?.summary ?? "");
  }, [editing, handoff?.summary]);

  return (
    <>
      <div className="mr-pane-head">
        <span>{handoff ? `What ${stage.name} handed over` : stage.name}</span>
        {/* The model label gives way first; the heading keeps its room. */}
        <span className="mr-faint" style={{ fontSize: 13, flexShrink: 100 }}>
          {cell === "off" ? "off" : stageLabel(stage)}
        </span>
      </div>
      <div className="mr-pane-body">
        {editing ? (
          <>
            <textarea
              className="mr-textarea"
              rows={10}
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              aria-label="Handoff summary"
              autoFocus
            />
            <div className="mr-row-actions">
              <button type="button" className="mr-btn is-ghost is-small" onClick={() => setEditing(false)}>
                Cancel
              </button>
              <button
                type="button"
                className="mr-btn is-teal is-small"
                onClick={() => {
                  void editHandoff(draft);
                  setEditing(false);
                }}
              >
                Save handoff
              </button>
            </div>
          </>
        ) : handoff ? (
          <HandoffBody handoff={handoff} />
        ) : (
          <p className="mr-lede">{explain(stage, cell, prev)}</p>
        )}

        {!editing && (fan?.candidates.length || stage.fan_out?.candidates.length) ? (
          <>
            <h3 className="mr-section-title">Models</h3>
            <ul className="mr-cands">
              {(fan?.candidates ?? stage.fan_out?.candidates ?? []).map((c, i) => {
                const picked = !!c.id && fan?.selection?.candidate === c.id;
                return (
                  <li key={c.id ?? i} className={picked ? "is-picked" : undefined}>
                    {picked ? <Check size={14} /> : <span style={{ width: 14 }} />}
                    {c.harness} · <code>{c.model}</code>
                    {"status" in c && <span className="mr-faint"> · {String(c.status)}</span>}
                    {picked && <span> · kept</span>}
                  </li>
                );
              })}
            </ul>
          </>
        ) : null}

        {!editing && lastError && cell !== "done" && <div className="mr-error-box">{lastError}</div>}

        {!editing && attempts.length > 1 && (
          <p className="mr-note">
            {attempts.length} attempts. The last one used <code>{attempts[attempts.length - 1].model}</code>.
          </p>
        )}

        {!editing && (canEdit || (cell === "done" && !detail.active)) && (
          <div className="mr-row-actions">
            {canEdit && (
              <button type="button" className="mr-btn is-ghost is-small" onClick={() => setEditing(true)}>
                <Pencil size={13} /> Edit handoff
              </button>
            )}
            {cell === "done" && !detail.active && (
              <button
                type="button"
                className="mr-btn is-ghost is-small"
                onClick={() => void forkRun(stage.id)}
                title={`Start a new run that reuses everything up to ${stage.name}`}
              >
                <GitFork size={13} /> New run from here
              </button>
            )}
          </div>
        )}
      </div>
    </>
  );
}

function logClass(line: string): string | undefined {
  if (line.startsWith("✗") || /\berror\b/i.test(line)) return "is-err";
  if (line.startsWith("✓")) return "is-ok";
  if (line.startsWith("⚙")) return "is-tool";
  if (line.startsWith("∴") || line.startsWith("↳")) return "is-dim";
  if (line.startsWith("── ")) return "is-head";
  return undefined;
}

const HANDOFF_LINE = /^<router-handoff>([\s\S]*)<\/router-handoff>$/;

/** A harness's raw `<router-handoff>{…}</router-handoff>` line reads as one short line. */
function displayLine(line: string): string {
  const m = HANDOFF_LINE.exec(line.trim());
  if (!m) return line;
  try {
    const h = JSON.parse(m[1]) as HandoffDto;
    return `↳ Handed over: ${h.summary || "(no summary)"}${h.verdict ? ` · verdict ${h.verdict}` : ""}`;
  } catch {
    return "↳ Handed over (see Handoff)";
  }
}

const SECTION = /^── (.+?) · attempt (\d+) · /;

/** The log lines of one attempt, cut at its `── Stage · attempt N · …` header. */
function attemptLines(logs: string[], stageName: string, attempt: number): string[] | null {
  let on = false;
  let found = false;
  const out: string[] = [];
  for (const line of logs) {
    const m = SECTION.exec(line);
    if (m) {
      on = m[1] === stageName && Number(m[2]) === attempt + 1;
      found ||= on;
    }
    if (on) out.push(line);
  }
  return found ? out : null;
}

function defaultSelection(detail: RunDetailDto): LaneSelection {
  const { run } = detail;
  const cursor = Math.max(0, Math.min(run.cursor, run.workflow.stages.length - 1));
  const n = run.stages[cursor]?.attempts.length ?? 0;
  return { stage: cursor, attempt: n ? n - 1 : -1 };
}

export function RunView() {
  const { activeProject, activeRun, activeRunId, setView } = useAppStore();
  if (activeProject && !activeRun && activeRunId) {
    return <div className="mr-empty" aria-busy="true" />;
  }
  if (!activeProject || !activeRun) {
    return (
      <div className="mr-empty">
        <h2>No run selected</h2>
        <p>Pick a run on the left, or start a new one.</p>
        <button type="button" className="mr-btn is-teal" onClick={() => setView("new")}>
          New run
        </button>
      </div>
    );
  }
  // Keyed by run: a fork swaps the run in place, and no scrub, replay, or axis state carries over.
  return <RunScreen key={activeRun.run.id} project={activeProject.project.path} activeRun={activeRun} />;
}

type Tab = "output" | "terminal" | "changes" | "handoff";

function RunScreen({ project, activeRun }: { project: string; activeRun: RunDetailDto }) {
  const { runTab, setRunTab, runDiff, cancelRun, refreshRuns } = useAppStore();
  const [sel, setSel] = useState<LaneSelection>(() => defaultSelection(activeRun));
  const [tab, setTab] = useState<Tab>(() => (runTab === "terminal" ? "terminal" : "output"));
  const [editing, setEditing] = useState(false);
  const [focusKey, setFocusKey] = useState(0);
  const [axis, setAxis] = useState<Axis>("time");
  const [replayKey, setReplayKey] = useState(0);
  const [allOutput, setAllOutput] = useState(false);
  const [changeScope, setChangeScope] = useState<"stage" | "run">("stage");
  // Tagged with the stage it was fetched for, so another stage's diff never shows.
  const [stageDiffFor, setStageDiff] = useState<{ stage: string; diff: RunDiffDto } | null>(null);
  const [history, setHistory] = useState<StatsDto | null>(null);

  // Follow the run as it moves between stages, but not on every log line.
  const { id: runId, cursor, status } = activeRun.run;
  const attemptsAtCursor = activeRun.run.stages[cursor]?.attempts.length ?? 0;
  useEffect(() => {
    setSel(defaultSelection(activeRun));
    setEditing(false);
  }, [runId, cursor, status, attemptsAtCursor]); // eslint-disable-line react-hooks/exhaustive-deps

  // The store asks for the terminal (a stage went interactive); honour it.
  useEffect(() => {
    if (runTab === "terminal") setTab("terminal");
  }, [runTab]);

  // Leaving the terminal tells the store too, so its next request for the terminal is a change.
  const showTab = (t: Tab) => {
    setTab(t);
    setRunTab(t === "terminal" ? "terminal" : "feed");
  };
  const focusTerminal = () => {
    showTab("terminal");
    setFocusKey((k) => k + 1);
  };
  const banner = useBanner(activeRun, focusTerminal, () => {
    setSel({ stage: activeRun.run.cursor, attempt: -2 });
    showTab("handoff");
    setEditing(true);
  });

  const { run } = activeRun;
  const stages = run.workflow.stages;
  const cells = runCells(run, activeRun.interactive_live);
  const stage = stages[sel.stage];
  const canTerminal =
    (run.status === "interactive" && !activeRun.active) || activeRun.interactive_live || activeRun.has_detached_terminal;
  const shown: Tab = tab === "terminal" && !canTerminal ? "output" : tab;
  // A stage left running in a detached terminal is still live.
  const live = activeRun.active || activeRun.interactive_live || activeRun.has_detached_terminal;
  const waiting = !activeRun.active && run.status === "awaiting_confirmation";
  const tokens = runTokens(run);

  // Past runs of this project give each stage an expected duration, drawn as
  // forecast clips while the run is live.
  useEffect(() => {
    if (!live) return;
    let gone = false;
    transport
      .getStats(project, false)
      .then((s) => !gone && setHistory(s))
      .catch(() => {});
    return () => {
      gone = true;
    };
  }, [project, runId, live]);
  const forecast = useMemo(
    () =>
      run.workflow.stages.map((st) => stageMedianMs(history?.rows, st)?.median_ms ?? null),
    [history, run.workflow.stages],
  );

  // A live run's elapsed time is on the lanes' ruler, which ticks.
  const span = (() => {
    if (live || waiting) return null;
    const ms = runSpanMs(run, false, Date.now());
    return ms == null ? null : formatDuration(ms);
  })();

  // A stage's own changes come from the router's tree snapshots for that stage.
  useEffect(() => {
    if (shown !== "changes" || changeScope !== "stage" || !stage) return;
    let gone = false;
    const id = stage.id;
    transport
      .getRunDiff(project, run.id, id)
      .then((d) => !gone && setStageDiff({ stage: id, diff: d }))
      .catch(
        () =>
          !gone &&
          setStageDiff({ stage: id, diff: { run_id: run.id, files: [], patch: "", note: "Couldn't load this stage's changes." } }),
      );
    return () => {
      gone = true;
    };
  }, [shown, changeScope, stage?.id, run.id, project, run.updated_at]); // eslint-disable-line react-hooks/exhaustive-deps

  const attempt = sel.attempt >= 0 ? run.stages[sel.stage]?.attempts[sel.attempt] : undefined;
  const section = stage && sel.attempt >= 0 ? attemptLines(activeRun.logs, stage.name, sel.attempt) : null;
  const lines = (allOutput || !section ? activeRun.logs : section).map(displayLine);
  // A live update keeps showing this stage's last diff until the new one lands.
  const stageDiff = stageDiffFor && stage && stageDiffFor.stage === stage.id ? stageDiffFor.diff : null;
  const diff = changeScope === "stage" ? stageDiff : runDiff;

  return (
    <div className="mr-run-screen">
      <header className="mr-run-head">
        <div className="mr-run-title">
          <h1 title={run.task}>{run.task}</h1>
          <div className="mr-run-meta">
            <span>{run.workflow.name}</span>
            {span && <span className="mr-num">{span}</span>}
            {tokens > 0 && <span className="mr-num">{shortTokens(tokens)} tok</span>}
            {activeRun.cost_summary.usd != null && activeRun.cost_summary.usd > 0 && (
              <span className="mr-num">${activeRun.cost_summary.usd.toFixed(2)}</span>
            )}
            <span>{run.workspace !== run.project ? "worktree" : "in your checkout"}</span>
            {run.attachments?.length ? (
              <span
                title={run.attachments
                  .map((a) => `${a.source}${a.commit ? ` @ ${a.commit.slice(0, 12)}` : ""}${a.stage ? ` (stage ${a.stage})` : ""}`)
                  .join("\n")}
              >
                {run.attachments.length} {run.attachments.length === 1 ? "attachment" : "attachments"}
              </span>
            ) : null}
          </div>
        </div>
        <div className="mr-seg is-small" role="group" aria-label="Axis">
          <button type="button" aria-selected={axis === "time"} onClick={() => setAxis("time")}>
            Time
          </button>
          <button
            type="button"
            aria-selected={axis === "tokens"}
            onClick={() => setAxis("tokens")}
            disabled={tokens === 0}
            title={tokens === 0 ? "This run's harnesses reported no token counts" : "Clip width is token spend"}
          >
            Tokens
          </button>
        </div>
        <button
          type="button"
          className="mr-btn is-ghost is-small"
          onClick={() => {
            setAxis("time");
            setReplayKey((k) => k + 1);
          }}
          disabled={!run.stages.some((s) => s?.attempts.length)}
          title="Watch the run build up from its first attempt"
        >
          <RotateCcw size={13} /> Replay
        </button>
      </header>

      <Banner model={banner} />

      <Lanes
        run={run}
        cells={cells}
        axis={axis}
        live={live}
        waiting={waiting}
        selected={sel}
        replayKey={replayKey}
        forecast={forecast}
        onSelect={(s) => {
          setSel(s);
          setEditing(false);
          if (shown === "handoff" && s.attempt >= 0) showTab("output");
        }}
        onHandoff={(i) => {
          setSel({ stage: i, attempt: -2 });
          setEditing(false);
          showTab("handoff");
        }}
      />

      <section className="mr-pane mr-inspect" aria-label="Selected stage">
        <div className="mr-pane-head">
          <div className="mr-inspect-title">
            {stage && (
              <>
                <i className="mr-swatch" style={{ background: harnessColor(stage) }} />
                <b>{stage.name}</b>
                <span className="mr-faint">
                  {sel.attempt >= 0 && attempt
                    ? `attempt ${sel.attempt + 1}${SEP}${attempt.finished_at ? formatDuration(new Date(attempt.finished_at).getTime() - new Date(attempt.started_at).getTime()) : live ? "running" : "stopped"}${attemptTokens(attempt) ? `${SEP}${shortTokens(attemptTokens(attempt))} tok` : ""}`
                    : stage.role === "ship"
                      ? "router · new branch"
                      : stageLabel(stage)}
                </span>
              </>
            )}
          </div>
          <div className="mr-tabs" role="tablist">
            {canTerminal && (
              <button type="button" role="tab" aria-selected={shown === "terminal"} onClick={focusTerminal}>
                {activeRun.interactive_live && <i className="mr-live-dot" />}
                Terminal
              </button>
            )}
            {(["output", "changes", "handoff"] as const).map((t) => (
              <button
                key={t}
                type="button"
                role="tab"
                aria-selected={shown === t}
                onClick={() => {
                  showTab(t);
                }}
              >
                {t === "output" ? "Output" : t === "changes" ? "Changes" : "Handoff"}
              </button>
            ))}
          </div>
        </div>

        {shown === "terminal" ? (
          <GhosttyTerminal
            key={run.id}
            project={project}
            runId={run.id}
            readyHandoff={activeRun.ready_handoff}
            focusKey={focusKey}
            onDetached={() => {
              showTab("output");
              void refreshRuns();
            }}
            onCancel={() => void cancelRun()}
          />
        ) : shown === "changes" ? (
          <>
            <div className="mr-subbar">
              <div className="mr-seg is-small" role="group" aria-label="Changes from">
                <button type="button" aria-selected={changeScope === "stage"} onClick={() => setChangeScope("stage")}>
                  {stage?.name ?? "This stage"}
                </button>
                <button type="button" aria-selected={changeScope === "run"} onClick={() => setChangeScope("run")}>
                  Whole run
                </button>
              </div>
              <span className="mr-faint">{diff ? `${diff.files.length} ${diff.files.length === 1 ? "file" : "files"}` : "Loading…"}</span>
            </div>
            <DiffViewer key={`${run.id}:${changeScope}:${stage?.id}`} files={diff?.files ?? []} patch={diff?.patch ?? ""} note={diff?.note} />
          </>
        ) : shown === "handoff" ? (
          stage && <StageDetail detail={activeRun} index={sel.stage} editing={editing} setEditing={setEditing} />
        ) : (
          <>
            {section && (
              <div className="mr-subbar">
                <span className="mr-faint">
                  {allOutput ? "All stages" : `${stage?.name}, attempt ${sel.attempt + 1}`}
                </span>
                <button type="button" className="mr-link" onClick={() => setAllOutput((v) => !v)}>
                  {allOutput ? "Only this attempt" : "Show all output"}
                </button>
              </div>
            )}
            {lines.length === 0 ? (
              <div className="mr-term-placeholder">
                {activeRun.active ? "Waiting for the agent's first output…" : "No output kept for this run. Each stage's handoff is under Handoff."}
              </div>
            ) : (
              <pre className="mr-log">
                {lines.map((line, i) => (
                  <div key={i} className={logClass(line)}>
                    {line}
                  </div>
                ))}
              </pre>
            )}
          </>
        )}
      </section>
    </div>
  );
}
