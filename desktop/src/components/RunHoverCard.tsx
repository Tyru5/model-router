import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { transport } from "../api/transport";
import type { RunDetailDto, RunListItem } from "../api/types";
import { attemptTokens, harnessColor, runSpanMs, shortTokens } from "../lanes";
import { cellText, formatDuration, relativeTime, runCells, runRowStatus, SEP } from "../runStatus";

// Run details by id, kept while the run's `updated_at` is unchanged, so moving
// back and forth over the sidebar fetches each run once.
const cache = new Map<string, { at: string; detail: RunDetailDto }>();
// One request per run and version at a time, shared by the row's prefetch and the card.
const inflight = new Map<string, Promise<RunDetailDto | null>>();

function cached(item: RunListItem): RunDetailDto | null {
  const hit = cache.get(item.summary.id);
  return hit && hit.at === item.summary.updated_at ? hit.detail : null;
}

/** Starts loading a run's details before its card shows. */
export function prefetchRun(project: string, item: RunListItem): Promise<RunDetailDto | null> {
  const hit = cached(item);
  if (hit) return Promise.resolve(hit);
  const key = `${item.summary.id}@${item.summary.updated_at}`;
  const pending = inflight.get(key);
  if (pending) return pending;
  const p = transport
    .getRun(project, item.summary.id)
    .then((detail) => {
      // A slower, older response never replaces a newer entry.
      const prev = cache.get(item.summary.id);
      // Compare as times: the backend's timestamps vary in fraction digits, so strings don't sort.
      if (!prev || Date.parse(prev.at) <= Date.parse(item.summary.updated_at)) cache.set(item.summary.id, { at: item.summary.updated_at, detail });
      return detail;
    })
    .catch(() => null)
    .finally(() => inflight.delete(key));
  inflight.set(key, p);
  return p;
}

interface Props {
  project: string;
  item: RunListItem;
  /** Viewport y of the hovered row's top edge. */
  anchorTop: number;
  /** Viewport x where the card starts (the sidebar's right edge plus a gap). */
  left: number;
  open: boolean;
}

/**
 * A run at a glance, beside its sidebar row: status, task, where and how long
 * it ran, and one line per stage. Information only; clicking the row opens it.
 */
export function RunHoverCard({ project, item, anchorTop, left, open }: Props) {
  const [detail, setDetail] = useState<RunDetailDto | null>(() => cached(item));
  const [top, setTop] = useState(anchorTop);
  const ref = useRef<HTMLDivElement>(null);
  const s = item.summary;

  useEffect(() => {
    // Keep showing this run's last details while a live run's newer ones load.
    setDetail((d) => cached(item) ?? (d?.run.id === item.summary.id ? d : null));
    let gone = false;
    void prefetchRun(project, item).then((d) => !gone && d && setDetail(d));
    return () => {
      gone = true;
    };
  }, [project, item]);

  // Align with the row, but keep the whole card on screen.
  useLayoutEffect(() => {
    const h = ref.current?.offsetHeight ?? 0;
    setTop(Math.max(8, Math.min(anchorTop - 6, window.innerHeight - h - 8)));
  }, [anchorTop, detail]);

  const { text, tint } = runRowStatus(item);
  const run = detail?.run;
  const attempts = run?.stages.flatMap((st) => st?.attempts ?? []) ?? [];
  const live = item.active || item.interactive_live || item.has_detached_terminal;
  const span = run ? runSpanMs(run, live, Date.now()) : null;
  const tokens = detail?.cost_summary.tokens || attempts.reduce((n, a) => n + attemptTokens(a), 0);
  const usd = detail?.cost_summary.usd;
  const cells = run ? runCells(run, detail?.interactive_live ?? false) : [];
  const handoff =
    detail?.ready_handoff ??
    [...(run?.stages ?? [])].reverse().find((st) => st?.handoff)?.handoff ??
    null;
  const error = s.error ?? run?.error ?? null;
  const started = new Date(s.created_at);

  return (
    <div
      ref={ref}
      className={`mr-hovercard ${open ? "is-open" : ""}`}
      style={{ top, left }}
      role="tooltip"
      id="mr-run-hovercard"
    >
      <div className="mr-hc-head">
        <span className={`is-tint-${tint}`}>{text}</span>
        <span className="mr-faint">{relativeTime(s.updated_at)}</span>
      </div>
      <p className="mr-hc-task">{s.task}</p>

      <dl className="mr-hc-meta">
        <div>
          <dt>Workflow</dt>
          <dd>{s.workflow}</dd>
        </div>
        <div>
          <dt>Where</dt>
          <dd>{s.worktree ? "Worktree" : "Your checkout"}</dd>
        </div>
        <div>
          <dt>Started</dt>
          <dd title={started.toLocaleString()}>
            {started.toLocaleDateString(undefined, { month: "short", day: "numeric" })}
            {", "}
            {started.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })}
          </dd>
        </div>
        <div>
          <dt>Took</dt>
          <dd className="mr-num">{span != null ? formatDuration(span) : "–"}</dd>
        </div>
        {tokens > 0 && (
          <div>
            <dt>Tokens</dt>
            <dd className="mr-num">{shortTokens(tokens)}</dd>
          </div>
        )}
        {usd != null && usd > 0 && (
          <div>
            <dt>Cost</dt>
            <dd className="mr-num">${usd.toFixed(2)}</dd>
          </div>
        )}
      </dl>

      <ol className="mr-hc-stages" aria-label="Stages">
        {run
          ? run.workflow.stages.map((st, i) => {
              const state = run.stages[i];
              const n = state?.attempts.length ?? 0;
              const model = state?.attempts[n - 1]?.model || st.model;
              const cell = cells[i];
              const word = cellText(cell, state).replace(`Done${SEP}`, "");
              return (
                <li key={st.id} className={`is-${cell}`}>
                  <i className="mr-swatch" style={{ background: cell === "off" ? "var(--faint)" : harnessColor(st) }} />
                  <b>{st.name}</b>
                  {n > 1 && <span className="mr-lane-count">×{n}</span>}
                  <small>{st.role === "ship" ? "router" : `${st.harness} · ${model}`}</small>
                  <em>{word}</em>
                </li>
              );
            })
          : Array.from({ length: s.enabled_stages || 3 }, (_, i) => <li key={i} className="is-loading" />)}
      </ol>

      {error ? (
        <p className="mr-hc-note is-error">{error}</p>
      ) : handoff?.summary ? (
        <p className="mr-hc-note">
          <span>Latest handoff</span>
          {handoff.summary}
        </p>
      ) : null}
    </div>
  );
}
