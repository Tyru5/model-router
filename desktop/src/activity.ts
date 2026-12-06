// Folds a run's attempt outputs into agents and their tool calls, the way
// zoetrope folds a transcript: one agent per stage or fan-out candidate
// attempt, each tool call pending until its result line arrives. Pure, and
// indexed by position in the replay, so the graph can show the run as it
// stood at any point. Attempts play one after another in the order they
// started; lines carry no timestamps, so overlapping attempts don't interleave.
import type { ActivityAttemptDto, AttemptDto } from "./api/types";

/** `unknown`: the attempt ended without a result line for the call. */
export type ToolState = "pending" | "ok" | "err" | "unknown";

export interface ToolCall {
  name: string;
  summary: string;
  state: ToolState;
  result?: string;
  /** Replay positions of the call and of its result. */
  at: number;
  end?: number;
}

export type StepKind = "tool" | "message" | "reasoning" | "error" | "finished" | "handoff" | "note";

export interface Step {
  kind: StepKind;
  text: string;
  at: number;
  /** A later line of the step before it (a multi-line message). */
  cont?: boolean;
  /** Index into `Agent.tools` for a tool step. */
  tool?: number;
}

export type AgentStatus = "running" | "done" | "failed" | "stopped";

export interface Agent {
  /** Unique within the run, and stable as later attempts arrive. */
  key: string;
  stage: number;
  candidate?: string;
  /** The engine's 1-based attempt number. */
  number: number;
  harness: string;
  model: string;
  provider?: string;
  /** How the attempt ended, from its record; `running` while it hasn't. */
  outcome: AgentStatus;
  usage?: AttemptDto["usage"];
  /** stdout.log couldn't be read. */
  unread: boolean;
  /** Replay positions of its start and its last line. */
  first: number;
  last: number;
  tools: ToolCall[];
  steps: Step[];
  /**
   * What each replay position from `first` to `last` is, stable across reads
   * (a stdout.log line by byte offset, or a check): a paused playhead keeps to
   * its line when the log tail rolls.
   */
  ids: string[];
}

export interface Activity {
  agents: Agent[];
  /** Replay positions run 0..events-1. */
  events: number;
  /** Replay position of every tool call, for the scrubber's sparkline. */
  toolMarks: number[];
}

/** `events.rs` lines that say nothing about the work: session IDs, turn tallies. */
const BOOKKEEPING = /^(session \S+( · .*)?|turn done( · .*)?)$/;

/**
 * A tool call line from `events.rs`, and what it says about the outcome:
 * `pending` until a result line answers it; a file change (`✎`) is reported
 * once done, `✎ ✗ ` when it wasn't applied; web searches (`⌕`) and Codex's MCP calls (`⚙`) never get a
 * result line, so their outcome is unknown and they answer no result.
 */
function toolOf(line: string, format: string): { name: string; summary: string; state: ToolState } | null {
  if (line.startsWith("⚙ ")) {
    const rest = line.slice(2).trim();
    const space = rest.indexOf(" ");
    const state: ToolState = format === "codex-jsonl" ? "unknown" : "pending";
    return space < 0
      ? { name: rest, summary: "", state }
      : { name: rest.slice(0, space), summary: rest.slice(space + 1), state };
  }
  if (line.startsWith("$ ")) return { name: "shell", summary: line.slice(2), state: "pending" };
  if (line.startsWith("⌕ ")) return { name: "search", summary: line.slice(2), state: "unknown" };
  if (line.startsWith("✎ ")) {
    // `events.rs` marks a patch Codex couldn't apply: `✎ ✗ update path`.
    const failed = line.startsWith("✎ ✗ ");
    return { name: "edit", summary: line.slice(failed ? 4 : 2), state: failed ? "err" : "ok" };
  }
  return null;
}

/** The attempt's status decides, not `finished_at`: the harness can have exited while router checks still run. */
function outcomeOf(a: ActivityAttemptDto, live: boolean): AgentStatus {
  if (a.status === "failed" || a.status === "blocked") return "failed";
  if (a.status === "cancelled") return "stopped";
  if (a.status === "running" || a.status === "pending" || a.status === "interactive") return live ? "running" : "stopped";
  return "done";
}

/** The attempt may still write: the engine hasn't recorded how it ended. */
export function unfinished(a: ActivityAttemptDto): boolean {
  return a.status === "running" || a.status === "pending" || a.status === "interactive";
}

/** `live`: the run is working now, so an unfinished attempt is still running. */
export function parseActivity(attempts: ActivityAttemptDto[], live: boolean): Activity {
  const agents: Agent[] = [];
  const toolMarks: number[] = [];
  const seen = new Map<string, number>();
  let at = 0;

  for (const a of attempts) {
    // A rewound fan-out round reuses candidate IDs and attempt numbers.
    const base = `${a.stage}|${a.candidate ?? ""}|${a.number}`;
    const n = seen.get(base) ?? 0;
    seen.set(base, n + 1);
    const agent: Agent = {
      key: `${base}|${n}`,
      stage: a.stage,
      candidate: a.candidate ?? undefined,
      number: a.number,
      harness: a.harness,
      model: a.model,
      provider: a.provider ?? undefined,
      outcome: outcomeOf(a, live),
      usage: a.usage,
      unread: a.events == null,
      first: at,
      last: at,
      tools: [],
      steps: [],
      ids: ["start"],
    };
    agents.push(agent);
    at += 1;
    const lines = (a.events ?? []).flatMap((e) =>
      e.lines.map((raw, i) => ({ raw, id: `${e.offset}:${i}`, opens: i === 0, plain: e.plain })),
    );
    // The line before was an assistant message or reasoning, or one of its
    // later lines, in the same event.
    let inMessage = false;

    for (const { raw, id, opens, plain } of lines) {
      // A message's later lines come in its own event: a new event (a tool
      // result included) starts afresh.
      if (opens) inMessage = false;
      // As written: trailing spaces can be part of a file name, and a blank
      // line part of a message.
      const line = raw;
      const here = at++;
      agent.last = here;
      agent.ids.push(id);
      // Plain output keeps its indentation, and is never a tool call or
      // result: a wrapper's own `$ …` line stays a note.
      if (a.format === "text" || plain) {
        agent.steps.push({ kind: "note", text: line, at: here });
        continue;
      }
      // A message's later lines are indented, and can look like anything
      // else, a `  ↳ …` result included; they belong to the message. Only
      // the two spaces the formatter adds come off: the rest is the message's.
      const continues = inMessage && line.startsWith("  ");
      const text = continues ? line.slice(2) : line.trimStart();
      if (continues) {
        const kind = agent.steps.at(-1)?.kind === "reasoning" ? "reasoning" : "message";
        agent.steps.push({ kind, text, at: here, cont: true });
        continue;
      }
      inMessage = line.startsWith("● ") || line.startsWith("∴ ");
      const tool = toolOf(line, a.format);
      if (tool) {
        agent.tools.push({
          name: tool.name,
          summary: tool.summary,
          state: tool.state,
          at: here,
          end: tool.state === "pending" ? undefined : here,
        });
        agent.steps.push({ kind: "tool", text: line, at: here, tool: agent.tools.length - 1 });
        toolMarks.push(here);
      } else if (text.startsWith("↳ ")) {
        // Results name no call, so each answers the oldest call still waiting;
        // calls that finish out of order swap results, as does a result whose
        // call left the tail while a later call waits. `↳ ✗ ` is how
        // `events.rs` marks a failure, so a passing result whose first line
        // starts with `✗ ` reads as failed too.
        const call = agent.tools.find((t) => t.state === "pending");
        // `↳ ✗` alone is a success that printed `✗`; a failure, even an
        // empty one, keeps the space.
        const failed = text.startsWith("↳ ✗ ");
        if (call) {
          call.state = failed ? "err" : "ok";
          call.result = text.slice(failed ? 4 : 2).trim();
          call.end = here;
        } else {
          // Its call is gone (before the 256 KiB tail): the result still shows.
          agent.steps.push({ kind: failed ? "error" : "note", text, at: here });
        }
      } else if (line.startsWith("● ")) {
        agent.steps.push({ kind: "message", text: line.slice(2), at: here });
      } else if (line.startsWith("∴ ")) {
        agent.steps.push({ kind: "reasoning", text: line.slice(2), at: here });
      } else if (line.startsWith("✓ ")) {
        agent.steps.push({ kind: "finished", text: line.slice(2), at: here });
      } else if (line.startsWith("✗ ")) {
        agent.steps.push({ kind: "error", text: line.slice(2), at: here });
      } else if (line.trim() && !BOOKKEEPING.test(line.trimEnd())) {
        agent.steps.push({ kind: "note", text, at: here });
      }
    }

    // The handoff from its record (messages show any `<router-handoff>` block
    // as written). It names no author: the router writes a placeholder or a
    // checks-only stage's own, the user can edit a summary, and a candidate's
    // source is recorded only after its checks. A checks-only stage's comes
    // from its check results, after them.
    const handoff = () => {
      if (a.handoff == null) return;
      const here = at++;
      agent.ids.push("handoff");
      agent.steps.push({ kind: "handoff", text: `Handoff: ${a.handoff}`, at: here });
      agent.last = here;
    };
    if (!a.checks_only) handoff();

    // The router's checks run after the harness: a call, then its result.
    for (const [k, check] of a.checks.entries()) {
      const call = at++;
      const end = at++;
      agent.ids.push(`check:${k}`, `check:${k}:end`);
      agent.tools.push({
        name: "check",
        summary: check.command,
        // A check that never ran (the stage was cancelled) has no verdict.
        state: check.status === "passed" ? "ok" : check.status === "failed" ? "err" : "unknown",
        result: check.outcome,
        at: call,
        end,
      });
      agent.steps.push({ kind: "tool", text: check.command, at: call, tool: agent.tools.length - 1 });
      toolMarks.push(call);
      agent.last = end;
    }
    if (a.checks_only) handoff();
  }

  return { agents, events: at, toolMarks };
}

/** An agent's status at replay position `cut`: working until its last line, then how it ended. */
export function statusAt(agent: Agent, cut: number): AgentStatus {
  return cut < agent.last ? "running" : agent.outcome;
}

/** A tool call as it stood at `cut`: waiting until its result, unknown if the agent ended first. */
export function toolAt(call: ToolCall, agent: Agent, cut: number): ToolState {
  if (call.end != null && call.end <= cut) return call.state;
  return statusAt(agent, cut) === "running" ? "pending" : "unknown";
}

/** Tool calls up to `cut`, grouped by name in the order they last ran, newest first. */
export function toolGroups(agent: Agent, cut: number): { name: string; count: number; state: ToolState }[] {
  const groups = new Map<string, { name: string; count: number; state: ToolState; at: number }>();
  for (const call of agent.tools) {
    if (call.at > cut) break;
    const g = groups.get(call.name) ?? { name: call.name, count: 0, state: "ok" as ToolState, at: 0 };
    g.count += 1;
    g.at = call.at;
    // The group shows its latest call: still running, or how it ended.
    g.state = toolAt(call, agent, cut);
    groups.set(call.name, g);
  }
  return [...groups.values()].sort((a, b) => b.at - a.at);
}
