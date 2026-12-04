import { useEffect, useState, type ReactNode } from "react";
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
import type { HandoffDto, RunDetailDto, StageConfig, StageStateDto } from "../api/types";
import { DiffViewer } from "../components/DiffViewer";
import { GhosttyTerminal } from "../components/GhosttyTerminal";
import { MarkdownView } from "../components/MarkdownView";
import { StageChannel } from "../components/StageChannel";
import { nextStage, runCells, stageLabel, type Cell, type Tint } from "../runStatus";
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
  if (line.startsWith("∴")) return "is-dim";
  return undefined;
}

function defaultStage(detail: RunDetailDto): number {
  const { run } = detail;
  const cursor = Math.min(run.cursor, run.workflow.stages.length - 1);
  // While a stage works, show what it was handed; once it stops, show the stage itself.
  const live = run.status === "interactive" || run.status === "running";
  if (live && cursor > 0 && run.stages[cursor - 1]?.status === "complete") return cursor - 1;
  return Math.max(0, cursor);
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
  return <RunScreen project={activeProject.project.path} activeRun={activeRun} />;
}

function RunScreen({ project, activeRun }: { project: string; activeRun: RunDetailDto }) {
  const { runTab, setRunTab, runDiff, cancelRun, refreshRuns } = useAppStore();
  const [selected, setSelected] = useState(() => defaultStage(activeRun));
  const [editing, setEditing] = useState(false);
  const [focusKey, setFocusKey] = useState(0);
  const [filter, setFilter] = useState("");

  // Follow the run as it moves between stages, but not on every log line.
  const { id: runId, cursor, status } = activeRun.run;
  useEffect(() => {
    setSelected(defaultStage(activeRun));
    setEditing(false);
  }, [runId, cursor, status]); // eslint-disable-line react-hooks/exhaustive-deps

  const banner = useBanner(
    activeRun,
    () => {
      setRunTab("terminal");
      setFocusKey((k) => k + 1);
    },
    () => {
      setSelected(activeRun.run.cursor);
      setEditing(true);
    },
  );

  const { run } = activeRun;
  const cells = runCells(run, activeRun.interactive_live);
  // A run reaching an interactive stage reads `interactive` before its
  // worker exits; the terminal can attach once it has.
  const canTerminal =
    (run.status === "interactive" && !activeRun.active) ||
    activeRun.interactive_live ||
    activeRun.has_detached_terminal;
  const tab = runTab === "terminal" && canTerminal ? "terminal" : runTab === "changes" ? "changes" : "feed";
  const logs = filter.trim()
    ? activeRun.logs.filter((l) => l.toLowerCase().includes(filter.toLowerCase()))
    : activeRun.logs;
  const fileCount = runDiff?.files.length ?? 0;

  return (
    <>
      <header className="mr-head">
        <div className="mr-crumb">
          {run.workflow.name}
          <span className="sep">·</span>
          <code>{run.id}</code>
          {activeRun.cost_summary.tokens > 0 && (
            <>
              <span className="sep">·</span>
              {activeRun.cost_summary.short}
            </>
          )}
          {run.workspace !== run.project && (
            <>
              <span className="sep">·</span>
              <GitBranch size={12} /> worktree
            </>
          )}
        </div>
        <h1>{run.task}</h1>
      </header>

      <Banner model={banner} />

      <StageChannel
        stages={run.workflow.stages}
        cells={cells}
        states={run.stages}
        selected={selected}
        onSelect={(i) => {
          setSelected(i);
          setEditing(false);
        }}
      />

      <div className="mr-split">
        <section className={`mr-pane ${tab !== "changes" ? "is-deep" : ""}`} aria-label="Run output">
          <div className="mr-pane-head">
            <div className="mr-tabs" role="tablist">
              {canTerminal && (
                <button type="button" role="tab" aria-selected={tab === "terminal"} onClick={() => setRunTab("terminal")}>
                  {activeRun.interactive_live && <i className="mr-live-dot" />}
                  Terminal
                </button>
              )}
              <button type="button" role="tab" aria-selected={tab === "feed"} onClick={() => setRunTab("feed")}>
                Output
              </button>
              <button type="button" role="tab" aria-selected={tab === "changes"} onClick={() => setRunTab("changes")}>
                Changes{fileCount > 0 && <span className="mr-faint">{fileCount}</span>}
              </button>
            </div>
            {tab === "feed" && activeRun.logs.length > 0 && (
              <input
                className="mr-filter"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder="Filter output"
                aria-label="Filter output"
              />
            )}
            {tab === "terminal" && !activeRun.interactive_live && activeRun.active && (
              <button type="button" className="mr-btn is-quiet is-small" onClick={() => void cancelRun()}>
                <X size={13} /> Cancel
              </button>
            )}
          </div>
          {tab === "terminal" ? (
            <GhosttyTerminal
              key={run.id}
              project={project}
              runId={run.id}
              readyHandoff={activeRun.ready_handoff}
              focusKey={focusKey}
              onDetached={() => {
                setRunTab("feed");
                void refreshRuns();
              }}
              onCancel={() => void cancelRun()}
            />
          ) : tab === "changes" ? (
            <DiffViewer key={run.id} files={runDiff?.files ?? []} patch={runDiff?.patch ?? ""} note={runDiff?.note} />
          ) : logs.length === 0 ? (
            <div className="mr-term-placeholder">
              {activeRun.active
                ? "Waiting for the agent's first output…"
                : filter
                  ? "No output matches the filter."
                  : "No output kept for this run. Each stage's handoff is on the right."}
            </div>
          ) : (
            <pre className="mr-log">
              {logs.map((line, i) => (
                <div key={i} className={logClass(line)}>
                  {line}
                </div>
              ))}
            </pre>
          )}
        </section>

        <section className="mr-pane" aria-label="Stage details">
          {run.workflow.stages[selected] && (
            <StageDetail detail={activeRun} index={selected} editing={editing} setEditing={setEditing} />
          )}
        </section>
      </div>
    </>
  );
}
