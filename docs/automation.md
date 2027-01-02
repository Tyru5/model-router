# CLI and automation

Every subcommand uses the same engine, run records, and history as the TUI.
Generated from `model-router --help` and `model-router SUBCOMMAND --help`.

## Global options

Accepted before or after any subcommand.

| Option | Meaning |
| --- | --- |
| `-C, --project DIR` | Project directory. Default: nearest parent with `.model-router.toml`, else the Git root, else the current directory. |
| `--config FILE` | Use this config instead of project/global ([precedence](configuration.md#files-and-precedence)). |
| `--no-animation` | Open the TUI without the startup animation. |
| `--metrics-file PATH` | Append structured JSONL metrics (`run_start`, `run_end`, `attempt_start`, `attempt_end`) to `PATH`. Also `MODEL_ROUTER_METRICS_FILE`. |
| `-h, --help` / `-V, --version` | Help / version. |

## Run and recover

### `run`

Execute a workflow and persist its state and artifacts.

| Option | Meaning |
| --- | --- |
| `-w, --workflow NAME` | Workflow (default: the first). |
| `--task TEXT` | Task text. |
| `--task-file FILE` | Import a local Markdown/UTF-8 task (≤ 32 KiB; relative to the shell's cwd). |
| `--task-url URL` | Import a text URL or GitHub issue/PR/file URL (≤ 32 KiB). |
| `--worktree` | Isolated Git worktree from committed `HEAD`. |
| `--unattended` | Run every stage unattended this time. |
| `--with-review` | Enable existing review stages this time (adds none). |
| `--notify` | Notify when the run needs input, stops, or completes (also `MODEL_ROUTER_NOTIFY=1`). Before exiting, waits up to 5 s for a webhook still being sent. |

Use one of `--task`, `--task-file`, `--task-url`. An untrusted project config
is refused ([trust](safety.md#project-trust)). Interactive stages open their
native terminal; `Ctrl+B` detaches to a waiting view (`t` reattach, `d` leave
it running in the background and exit, `c`/`q` stop). `resume ID` reattaches
to a stage left running. Checkpoints prompt at the terminal (`a` accepts).

### `resume ID`

Resume a run. Retry and model changes are explicit.

| Option | Meaning |
| --- | --- |
| `--retry` | Retry the current stage. |
| `--interactive` | Retry it interactively. |
| `--model MODEL` | Retry with another native model ID. |
| `--advance` | Accept the checkpoint's handoff, waiver, or ship preview. |
| `--allow-repair` | One more review repair pass after the limit stopped the run. |
| `--retry-candidate STAGE/CANDIDATE` | Rerun one stopped fan-out candidate, keeping the others. |
| `--budget-usd N` / `--budget-tokens N` | Raise the run's cap (and any exceeded stage cap) to `N` and continue. |
| `--notify` | As for `run`. |
| `--release-groups` | First forget the process groups recovery left running for this run, without signalling them; prints each released ID. |

After a crash, `resume` first stops any surviving harness process group that
it can identify as the recorded one (see [safety](safety.md#process-cleanup))
and prints what it stopped. A group it cannot identify is left running and
stays recorded in the run, as does a group that keeps running after SIGTERM
once nothing proves it is the run's (SIGKILL is then skipped). While one is
alive, `resume` (with or without `--retry`, `--advance`, or other options)
and `fork` of that run exit with an error, and so do `run` and `rerun` in
the same checkout (not in a worktree of their own). The error names each
group, why it could not be identified, and
`kill -TERM -- -PGID` to stop it. A recorded group that has exited is dropped
without a message. If a group belongs to something else, check it, then run
`resume ID --release-groups`.

### `rerun ID`

New run from a saved run's task, workflow, and adapter snapshot (not the
current template). The original is unchanged.

| Option | Meaning |
| --- | --- |
| `--worktree` | Isolated worktree. Default: the saved run's choice. |
| `--unattended` | Run every stage unattended. |
| `--notify` | As for `run`. |

### `fork ID --stage STAGE`

New isolated run that continues a saved run from the checkpoint at the start
of `STAGE`. The fork gets its own worktree (from `HEAD`, then set to the
saved snapshot exactly), reuses the source's completed upstream handoffs
without running them, and runs `STAGE` and everything after it. Unlike
`resume --retry`, which keeps the files the last attempt changed, and
`rerun`, which repeats the whole workflow, a fork starts from saved files.
The source run, its workspace, and your checkout are unchanged. Nothing is
merged or shipped: inspect the fork's worktree, then `ship` it yourself. The
fork's changes, and what `ship` commits, are measured from where the source
run started, so they include the inherited upstream work (from the
checkpoint if the source's starting snapshot is gone).

| Option | Meaning |
| --- | --- |
| `--model MODEL` | Run `STAGE` with this model (not for fan-out stages). Later stages keep theirs. |
| `--unattended` | Run every stage unattended. |
| `--no-run` | Create the fork and print its ID; start it with `resume`. |
| `--notify` | As for `run`. |

The checkpoint is `STAGE`'s first attempt that started after every upstream
attempt finished, and its `tree_before` snapshot. The fork refuses, creating
nothing, when: the stage never started; the stage judges a fan-out (fork at
the fan-out stage instead); an upstream stage is not complete;
an upstream stage ran again after every attempt of `STAGE` started (a review
repair), so no snapshot matches the handoffs; a non-upstream stage changed
files before the checkpoint; the run has no snapshot (not Git) or it was
cleaned or pruned. If Git cannot reproduce the snapshot exactly (e.g.
attribute filters), the fork is saved as failed and says why. `report`
shows `Forked from:` and marks reused handoffs; `compare --source` compares
across a fork.

### `apply ID`

Apply a finished worktree run's changes back into the project checkout without
committing, pushing, or touching Git's index or branches. Uses `git apply` with
a 3-way merge fallback in a private index and leaves the checkout unchanged on
conflict. Refuses active runs, non-worktree runs, `protected_paths`, and
`.git` or `.model-router` paths. The CLI, TUI, desktop app, and MCP
`apply_run` apply only the change they previewed: when it changed since (an
interrupted run's live worktree), the apply is refused with nothing written.
The preview escapes control and invisible characters in file names.

| Option | Meaning |
| --- | --- |
| `--check` | Report clean apply, 3-way merge, or conflict without touching the checkout or its index. Merge prediction requires Git 2.32 or later (older Git reports a conflict). |
| `--yes` | Apply without asking after the preview (required without a terminal). |

### `ship ID`

Commit a completed run's changes on a new branch after a preview, using the
run's ship stage options, else the defaults ([shipping](workflows.md#shipping)).

| Option | Meaning |
| --- | --- |
| `--push` | Push the commit to the remote branch and set it as upstream. |
| `--draft-pr` | Open a draft PR with `gh`; implies `--push`. |
| `--yes` | Ship without asking after the preview (required without a terminal). |

## Inspect runs

### `history`

Saved runs, newest first, including damaged records (`DAMAGED RUN_ID  error`).

| Option | Meaning |
| --- | --- |
| `--status S` | Comma-separated: `active`, `pending`, `running`, `interactive`, `awaiting_confirmation`, `complete`, `failed`, `blocked`, `cancelled`, `damaged`. |
| `--search TEXT` | Runs whose ID, workflow, task, or status contains every word. |
| `--limit N` | At most `N` runs. |
| `--json` | JSON list. |
| `--sizes` | Include run and handoff directory sizes. |

Text listing strips terminal control sequences from saved workflow names; `--json` keeps the original data.

### `report ID`

Changes, checks, unresolved items, time, usage, cost, review summary. Works
for stopped runs too.

| Option | Meaning |
| --- | --- |
| `--json` | Data instead of text. |
| `--diff` | Print the patch of changes made during the run. |
| `--transitions` | Print only the status timeline (`transitions.jsonl`), or include it in the full `--json` report: every run, stage, and attempt change with time, cause (engine, user, recovery), and reason. |

Patch-only and timeline-only reports skip the provider price lookup. Full
reports, including `--json --transitions`, refresh stale prices only when the
saved run's executable settings remain approved. `cost`, including
`--all-projects`, uses the same check. Untrusted runs remain readable with
cached prices. Text reports, timelines, verification receipts, `history`,
`cost`, `compare`, `handoffs`, and `stats` strip terminal control sequences
from saved data; JSON preserves the original data as escaped strings.

The text and `--json` reports include **verification receipts** (`receipts`)
for each stage whose latest attempt ran router checks (for a fan-out stage,
its chosen candidate's), and for each test stage: the basis (`router_checks`, `router_checks_failed`,
`self_reported_only`, `waived`, `none`), required router checks passed out of
those configured, model-
reported passing tests, the Git tree the checks ran against (`snapshot`), and
`freshness`: `current` (the workspace still matches), `stale` with the changed
files, or `unavailable` with a reason (not Git, no snapshot recorded, snapshot
pruned, workspace gone). Freshness compares content, so reverting an edit
makes it current again. A receipt confirms the configured checks ran against
that snapshot; it says nothing about whether they are adequate.

### `handoffs ID`

What a stage receives of upstream handoffs, from the same code that builds
its prompt: bytes sent of each handoff's budget (14,000 bytes in total, at
most 5,000 each, nearest stage first), each field that was shortened or
omitted with item counts, and warnings when decisions, unresolved items, or
findings were lost. Upstream stages that contributed nothing are listed with
why. Reads only; no model call.

| Option | Meaning |
| --- | --- |
| `--stage STAGE` | Stage ID. Default: the run's current stage. |
| `--prompt` | Also print the prompt the stage would receive now. Text strips terminal control sequences; `--json` keeps the original. |
| `--json` | JSON, including the prompt. |

### `compare ID`

Model, mode, status, exit code, duration, router checks, and handoff
differences between two attempts of a stage. Text strips terminal control
sequences from saved model IDs and check commands.

| Option | Meaning |
| --- | --- |
| `--stage STAGE` | Stage ID. Default: the stage retried most recently. |
| `--attempts A B` | Attempt numbers. Default: the stage's last two. |
| `--source` | Compare the stage's last attempt with the rerun or fork source's last attempt. |

### `clean`

Previews removing runs and their artifacts (run directory, handoffs, snapshot
refs); `--yes` removes. Runs whose `run.lock` is held are skipped.

| Option | Meaning |
| --- | --- |
| `--older-than DAYS` | Only runs last updated more than `DAYS` ago. |
| `--status S,..` | Only these statuses (as `history --status`). |
| `--keep N` | Never remove the `N` newest runs (default 0). |
| `--worktrees` | Also `git worktree remove` each clean run worktree (never forced; branches stay). Repo-local clean and process filters are turned off for Git's check, so a worktree whose files need one is kept. |
| `--yes` | Remove instead of previewing. |

### `cost`

Estimated spend over saved runs, by harness and model ([cost.md](cost.md)).

| Option | Meaning |
| --- | --- |
| `--since AGE` | Only attempts started within `AGE`, e.g. `7d`, `12h`, `2w`. |
| `--all-projects` | Include every recent project, skipping missing or unreadable projects and reporting project count. |
| `--json` | JSON. |

Text output strips terminal control sequences from saved harness and model names; `--json` keeps the original data.

## Stats

`stats` ranks each (role, harness, model) seen in saved runs: samples, success
(completed with no failed, blocked, or cancelled attempt), mean retries,
repairs caused (implementation) or requested (review), review first-try pass
rate, failures, blocks, median duration, reported tokens and cost, router
check pass rate. Rows with fewer than five samples are marked `*`. Damaged
records are counted and skipped. Cached in `.model-router/stats-cache.json`.
Repair counts use the review and implementation the engine recorded, not
the order stages started. First-pass scores exclude implementations with no
downstream review and older runs whose repair targets were not recorded.

| Option | Meaning |
| --- | --- |
| `--role ROLE` | `research`, `planning`, `implementation`, `review`, `test`, `summary`, `custom`. |
| `--json` | JSON. |
| `--all-projects` | Include every recent project. |
| `--min-pass RATE` | Add a cost-quality shortlist (below). `RATE` is 0–1. |

Text tables, shortlists, and suggestion lines strip terminal control sequences from saved harness and model names; `--json` keeps the original data.

### Cost-quality shortlist

`stats --min-pass 0.8` (and `bench --min-pass`) lists assignments that
passed in at least that fraction of their verified samples, cheapest known
mean cost per sample first, then fastest
median duration. Each pick shows checks passed/verified, cost, median, and
sample count. A sample is verified when its stage has required router
checks, and passes when the stage completed with every one of them passing;
a stage that failed before its checks ran counts as a failure. Warnings
flag fewer than five verified samples (marked `*` and ranked after
well-sampled picks), samples without router checks, and samples with
unknown cost (unknown cost ranks after known). Assignments without required
router checks are left out as having no evidence; model-reported tests
never count. Advisory only: the
router never changes or substitutes a stage's model. `--json` adds
`shortlist`.

The TUI's `I` shows the same table. When a role has an assignment with ≥ 5
samples, a success rate 15 points higher, and no more repairs or retries, the
stage details show a hint like `History: claude/opus succeeded 9/10 here vs
4/8`. Advice only; nothing changes for you.

## Bench

`bench FILE` runs every task under every combination of stage assignments.
Each run gets its own Git worktree from committed `HEAD`, runs unattended
through the normal engine, and appears in history and stats.

| Option | Meaning |
| --- | --- |
| `--jobs N` | Runs at a time (default 1). |
| `--dry-run` | Show the matrix only. |
| `--allow-interactive` | Run interactive stages unattended instead of refusing. |
| `--min-pass RATE` | Add the [cost-quality shortlist](#cost-quality-shortlist) over variants (also appended to the `.md`). A cell is verified when the workflow has required router checks, and passes when the run completed with all of them passing. |

```toml
workflow = "Feature development"   # default: the first
repeat = 1                         # runs per (task, variant)
tasks = [
  { name = "greeting", text = "Add a --greeting flag with a test." },
  { name = "spec", file = "tasks/spec.md" },   # relative to the bench file
]

[[matrix]]                         # each axis multiplies the variants
stage = "implement"
assignments = [
  { harness = "claude", model = "opus" },
  { harness = "codex", model = "gpt-6-astra" },
]
```

Assignment fields: `harness`, `model`, `provider`, `effort`, `extra_args`.
Changing the harness clears provider, effort, harness settings, and extra
arguments unless given. Results: `.model-router/bench/bench-TIMESTAMP.json`
and `.md` (success, checks, repairs, duration, usage per variant and run).
`Ctrl+C` stops running stages and skips the rest. Example:
[examples/bench.toml](../examples/bench.toml).

## Configure and inspect

| Command | Purpose | Options |
| --- | --- | --- |
| `init` | Write a starter or preset workflow (reviews disabled) | `--global`, `--force`, `--preset quick-task\|full-feature\|bug-fix\|investigation\|best-of-3`, `--detect` (detect installed harnesses, clear models/effort to inherit defaults, keep read-only intent via native setting or router `sandbox = "read-only"`, and move review stages off the implementing harness when another is installed) |
| `presets` | List stage and workflow presets | |
| `validate` | Validate the workflow file; runs nothing | |
| `preview` | Exact argument vectors, no model launched | `-w, --workflow NAME`, `--task TEXT` (default `<your task>`) |
| `models HARNESS` | Model/mode selections, no inference request | |
| `harnesses` | Built-in and custom harnesses | `--spec [NAME]` (resolved spec JSON) |
| `providers [NAME]` | Router providers, or `NAME`'s `/models` (one listing request) | |
| `trust` | Trust this project's dangerous config sections | `--yes`, `--revoke` |
| `doctor` | Harness executables, versions, pins, provider keys, offline auth hints, flags; sandbox backend | `--json`, `--strict` |
| `completions SHELL` | Completion script for `bash`, `zsh`, `fish`, `elvish`, or `powershell`; works outside a project | `--bin NAME` (default `model-router`; `mr` for the alias) |

```sh
model-router completions zsh > ~/.zfunc/_model-router        # then: fpath+=~/.zfunc; compinit
model-router completions zsh --bin mr > ~/.zfunc/_mr
model-router completions bash > ~/.local/share/bash-completion/completions/model-router
model-router completions fish > ~/.config/fish/completions/model-router.fish
```

## Serve

`serve` exposes run tools to other agents: MCP on stdio and/or a loopback
JSON HTTP API with SSE events. Runs are unattended only.

| Option | Meaning |
| --- | --- |
| `--mcp` | MCP over stdin/stdout. |
| `--http ADDR` | HTTP API on `ADDR`, e.g. `127.0.0.1:8737` (port 0 picks one). |
| `--allow-remote` | Let `--http` bind non-loopback. Anyone with the token can run harnesses. |
| `--allow-root PATH` | Directory whose projects clients may name (repeatable). Default: the server's project only. |
| `--client-config CLIENT` | Print the snippet that registers this `serve --mcp` command (absolute program path, `-C`, `--config`, `--allow-root`, and `--metrics-file` or `MODEL_ROUTER_METRICS_FILE` as an absolute `--metrics-file`) with `claude`, `codex`, `cursor`, `gemini`, `opencode`, `vscode`, `amp`, `copilot`, `pi`, `omp`, `goose`, or `json` (`mcpServers`), then exit. Edits no file; refuses paths that are not UTF-8. Conflicts with `--mcp` and `--http`. |

```sh
claude mcp add model-router -- model-router serve --mcp -C /path/to/project
model-router -C /path/to/project serve --client-config codex >> ~/.codex/config.toml
```

Tools, prompts, resources, Codex setup, HTTP routes: [serve.md](serve.md).

## Schedules

Schedules created from the CLI (`schedules add`) or by a delegating stage's
agent (`schedule_task`; see [delegation.md](delegation.md)). A schedule fires
only after approval, and again after any edit, pause, or enable.

| Command | Effect |
| --- | --- |
| `schedules` / `schedules list [--json]` | Each schedule: approval state, trigger, workflow, task, pause reason. `--json` adds each schedule's approval `digest` (null when the config is untrusted). |
| `schedules add` | Create a schedule from the CLI: `--task TEXT` or `--task-file FILE`, optional `-w/--workflow NAME`, one trigger (`--every DUR`, `--at HH:MM`, `--cron "M H DOM MON DOW"`, or `--webhook`), optional `--tz` (`local` default, `UTC`, or `±HH:MM` for `--at`/`--cron`), optional `--id ID`, and `--approve` (approves immediately if the project is trusted). |
| `schedules approve ID [--digest D]` | Approve the schedule as it stands now (the project config must be trusted). With `--digest`, approve only if its digest is still `D`; a schedule edited since is refused. |
| `schedules pause ID` | Pause it; its approval is forgotten. |
| `schedules enable ID` | Enable it again; it needs approval. |
| `schedules delete ID` | Delete it. |
| `schedules tick` | Fire every approved, due schedule and drive its runs to an end; exits non-zero when one failed. For cron or systemd/launchd timers. |

`serve` fires due schedules every 30 s and drives their runs; `serve --http`
adds `POST /schedules/<id>/trigger` for webhook schedules. A tick that
neither claims an occurrence nor pauses a schedule leaves `schedules.json` untouched.

## Metrics export

Set `MODEL_ROUTER_METRICS_FILE=/path/to/metrics.jsonl` or pass
`--metrics-file PATH` to append one JSON object per line for `run_start`,
`run_end`, `attempt_start`, and `attempt_end` events. Appends are serialized
with an advisory file lock (`flock` on Unix) and written in a single `O_APPEND`
write so concurrent CI jobs or `bench --jobs` runs never interleave lines. Each
record includes `schema_version`, `event`, `timestamp`, `run_id`, `workflow`,
`project`, and `status`, plus stage/attempt fields (`stage_id`, `stage_name`,
`attempt`, `candidate`, `harness`, `model`, `role`, `mode`, `duration_ms`,
`tokens`, `input_tokens`, `output_tokens`, `cache_read_tokens`,
`cache_write_tokens`, `estimated_usd`, `exit_code`) where applicable. No
prompts, task text, or credentials are written.

`run_end` is written each time the run stops (complete, failed, blocked, or
cancelled). An attempt that fails and is retried automatically (`retry`) ends
with `attempt_end` only; the run's `run_end` comes once the run stops.

## Scripting notes

- Without a terminal, `run`/`resume` stop at interactive stages (resume from a
  terminal) and at checkpoints (accept later with `resume ID --advance`);
  `ship` needs `--yes`.
- `--json` exists on `history`, `report`, `cost`, `stats`, `doctor`.
- Artifacts for every run: `.model-router/runs/RUN_ID/`
  ([layout](workflows.md#artifacts)).
