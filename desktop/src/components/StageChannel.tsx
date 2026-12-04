import type { StageConfig, StageStateDto } from "../api/types";
import { cellText, stageModelText, type Cell } from "../runStatus";

// Stages flow left to right like a channel. A fan-out stage splits into two lanes.
const MID = 40;
const LANES = [20, 60];

function segClass(cells: Cell[], i: number): string {
  const to = cells[i + 1];
  if (to === "off" || cells[i] === "off") return "is-off";
  if (to === "done" || to === "gate" || to === "failed" || to === "stopped") return "is-done";
  if ((to === "live" || to === "running") && cells[i] === "done") return "is-flowing";
  return "is-next";
}

interface StageChannelProps {
  stages: StageConfig[];
  cells: Cell[];
  states?: StageStateDto[];
  selected?: number;
  onSelect?: (index: number) => void;
  /** Hide the per-stage status line (for workflows that are not running). */
  hideState?: boolean;
}

export function StageChannel({ stages, cells, states, selected, onSelect, hideState }: StageChannelProps) {
  const n = stages.length;
  if (n === 0) return null;
  const w = 1000 / n;
  const cx = (i: number) => w * (i + 0.5);
  const fan = (i: number) => (stages[i]?.fan_out?.candidates.length ?? 0) > 1;

  const paths: { key: string; cls: string; d: string }[] = [];
  for (let i = 0; i < n - 1; i++) {
    const x1 = cx(i);
    const x2 = cx(i + 1);
    const cls = segClass(cells, i);
    const from = fan(i) ? LANES : [MID];
    const to = fan(i + 1) ? LANES : [MID];
    const pairs =
      from.length === to.length
        ? from.map((y, k) => [y, to[k]] as const)
        : from.flatMap((y1) => to.map((y2) => [y1, y2] as const));
    for (const [y1, y2] of pairs) {
      const d =
        y1 === y2 ? `M${x1} ${y1} H${x2}` : `M${x1} ${y1} C${x1 + w * 0.55} ${y1} ${x2 - w * 0.45} ${y2} ${x2} ${y2}`;
      const key = `${i}-${y1}-${y2}`;
      if (cls === "is-flowing") {
        paths.push({ key: `${key}-b`, cls: "is-done", d });
      }
      paths.push({ key, cls, d });
    }
  }

  return (
    <div className="mr-channel-scroll">
      <div
        className="mr-channel"
        style={{ gridTemplateColumns: `repeat(${n}, minmax(132px, 1fr))`, minWidth: n * 138 }}
      >
        <svg viewBox="0 0 1000 80" preserveAspectRatio="none" aria-hidden="true">
          {paths.map((p) => (
            <path key={p.key} className={`mr-flow ${p.cls}`} d={p.d} />
          ))}
        </svg>
        {stages.map((s, i) =>
          (fan(i) ? LANES : [MID]).map((y) => (
            <span
              key={`${s.id}-${y}`}
              className={`mr-node is-${cells[i]} ${fan(i) ? "is-small" : ""} ${selected === i ? "is-selected" : ""}`}
              style={{ left: `${cx(i) / 10}%`, top: y }}
            />
          )),
        )}
        {stages.map((s, i) => {
          const body = (
            <>
              <span className="mr-col-name">{s.name}</span>
              <span className="mr-col-model">{stageModelText(s, cells[i])}</span>
              {!hideState && (
                <span className={`mr-col-state is-${cells[i]}`}>{cellText(cells[i], states?.[i])}</span>
              )}
            </>
          );
          return onSelect ? (
            <button
              type="button"
              key={s.id}
              className={`mr-col ${selected === i ? "is-selected" : ""}`}
              onClick={() => onSelect(i)}
              aria-pressed={selected === i}
            >
              {body}
            </button>
          ) : (
            <div key={s.id} className="mr-col">
              {body}
            </div>
          );
        })}
      </div>
    </div>
  );
}
