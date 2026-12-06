# Safety model

- The router runs harnesses with **your** logins; it stores no credentials.
- It never commits, pushes, or opens PRs, except an enabled
  [ship stage](workflows.md#shipping) after you confirm its preview.
- It never enables a permission bypass by default.
- A cloned repository's config cannot run commands or redirect keys until you
  [trust](#project-trust) it.
- An OS [sandbox](#sandboxing) around harnesses is available, off by default.

## Project trust

A project's `.model-router.toml` could run commands or send keys elsewhere.
These sections take effect only after you trust the file:

- custom adapters (`[adapters.*]`, including spec fields that reach the
  executable; `follow_up_args` enters the trust digest only when set);
- stage `checks`, `extra_args`, and workflow or stage lifecycle `hooks`
  (`before_stage`, `after_stage`, `before_ship`, `on_failure`);
- permission settings that loosen a harness (`danger-full-access`,
  `bypassPermissions`, `yolo`, Cursor sandbox `disabled`, Aider `yes-always`,
  Goose `auto`, Copilot `allow-all-tools`);
- router sandbox loosening: a stage `sandbox` weaker than the workflow
  default would give it, `sandbox_writable` paths, `sandbox_session_bus = true`,
  `sandbox_fallback = "warn"`;
- ship stages with `confirm = false` (while untrusted, ship stages ask first),
  `secret_scan = false` (forced on while untrusted), or a `secret_scanner`
  command;
- providers with their own `base_url`, or a key variable other than the preset's;
- stage `attachments` that fetch a Git repository or read a file outside the
  project (a relative file inside it needs no trust).

```sh
model-router trust          # list the sections and confirm
model-router trust --yes    # trust without asking
model-router trust --revoke
```

Trust is a SHA-256 digest of those sections per project in
`<config dir>/trust.json`; any change asks again.

The review (CLI, TUI, and desktop dialog) escapes control characters and
invisible characters that reorder or hide text, such as bidi overrides and
isolates, zero-width characters, and line separators, as `\u{...}`, so an item
reads in the order it runs. Ship previews (CLI, TUI, and desktop dialog)
escape the commit message, PR text, and paths the same way; the confirmation
digest covers the raw plan. Paths and other one-line fields escape line breaks
too. The CLI escapes its error messages, protected-path refusals, and the ship
report before printing them.

| Entry point | Untrusted config |
| --- | --- |
| `run` | Refused; lists what it would run. |
| TUI | Asks once: trust, continue with them ignored (saving keeps them in the file), or quit. |
| `serve` | Refused for that project until `model-router -C DIR trust`. |
| Other commands | Ignore the sections and say so. |

A checks-only test stage (`execution = "checks-only"`) runs only its `checks`,
so it needs no trust beyond theirs. With the checks ignored, creating a run
refuses the stage (in the TUI and through `Run::create` callers too); the
stage's harness is never launched in their place.

Your global config and a `--config` file are always trusted.

Saved runs are checked against the commands and permission policies they will
actually execute before retry, rerun, interactive recovery, apply (including
its preview), or ship; a harness that
outlived its `mr` can still be reattached, stopped, or left to end, but its
stage's checks run only while the run is approved. New runs keep
an approval digest outside the workspace in `<config dir>/run-approvals/`,
including runs created from global or explicit configs. Changing saved commands,
a checks-only stage's `execution`,
effective sandbox, network, or native permission settings, or anything else in
the saved workflow (stage order, `when_changed`, roles, `enabled`, checks and
`required`, `require_router_checks`, budgets, `review_quorum`, `protected_paths`,
policies, ship options) invalidates that approval. A stage's `mode` and models
are left out: retry, take-over, and `--unattended` change them, and they grant
no permission. Raising a budget (`resume --budget-usd`/`--budget-tokens`, `[B]`)
moves the approval to the raised caps. The approval also covers the run's
attachment copies (name, source, size, SHA-256, commit), and prompts read only
copies inside the run's `attachments/` directory whose hash still matches. A receipt written by v0.4.0 or earlier
covered only commands and permissions; it is accepted while those still match
and is rewritten on first use to cover the whole workflow (new receipts start
with `v2 `). A config cannot reapprove a run whose digest no longer matches;
to replay such a run anyway, review its run.json, run `trust --revoke`, and
trust the matching config again. An update to model-router that changes how
settings are assessed (for example, which harness settings escalate) can
also stop older approvals from matching; they recover the same way.
A saved run must also keep the workspace, run directory, and candidate
worktree paths that follow from its project and ID, attempt and candidate
patch paths inside that run's own directories (with no link inside them
leading out),
valid stage and
fan-out candidate IDs (letters, digits, `-` and `_`), only the candidate IDs
its workflow gives each stage, and Git object names as its snapshots. A running attempt's recorded terminal is reattached to only when it
is a socket in the terminal host's private socket directory; otherwise the
attempt counts as interrupted. A recorded or reported harness session ID
that could pass as an option is never given to a harness. A run recorded
through a link to its project is respelled to the project as it resolves now,
so the link is never followed again. `trust --revoke` also removes the project's saved-run
approvals. Older runs, or runs without an approval digest, can replay only when
their executable settings and policies are still present in the current trusted
config. To reapprove one, restore and trust the matching config, or explicitly
select a matching user-owned file with `--config`. That file is read afresh;
cached TUI settings cannot undo a revocation. A currently loaded global config
remains trusted without a project approval.

## Harness permissions

Each harness enforces its own permissions. The router inherits them unless a
stage sets `harness_settings` or extra arguments; see
[harnesses.md](harnesses.md#permission-settings). Stage instructions such as
"do not modify code" are intent, not enforcement.

## Sandboxing

An optional OS-level filesystem sandbox around any harness.

```toml
[[workflows]]
sandbox_default = "by-role"     # off | read-only | workspace-write | by-role

[[workflows.stages]]
id = "review"
sandbox = "read-only"           # unset inherits sandbox_default
sandbox_writable = ["~/.npm"]   # extra writable paths
sandbox_network = false         # default true: harnesses need their APIs
sandbox_session_bus = true      # default false: keeps the D-Bus session bus
sandbox_fallback = "warn"       # default "refuse"
```

| Mode | Writable |
| --- | --- |
| `read-only` | Attempt directory, run's handoff directory, a private `/tmp`, harness state (`~/.<harness>`, `~/.config/<harness>`, `~/.local/share/<harness>`, `~/.cache`, `~/.local/state`, `~/.claude.json` for Claude), `sandbox_writable`. Everything is readable. |
| `workspace-write` | The above plus the workspace and, for linked worktrees, their Git directories, except the workspace's `.model-router` directory (run records, other runs), which stays read-only apart from the attempt and handoff directories; a stage refuses to start when that directory is a symbolic link, which it could replace. |
| `by-role` | `read-only` for research, planning, review, summary; `workspace-write` otherwise. |

In every mode a stage can write inside its attempt and handoff directories but
cannot remove or replace them, and a stage refuses to start when either is a
symbolic link: later stages are granted the same directories. The router's own
files there, such as check logs and candidate patches, replace whatever the
stage left at their names rather than writing through a link. This assumes
nothing from the stage still runs: a process it detached into its own session
outlives the harness (the sandbox has no process namespace), keeps the stage's
write access, and could race those writes.

In every mode a sandboxed stage cannot change the workspace's Git config, its
`config.worktree`, or its hooks directory (created when missing), nor, in a
linked worktree, its `.git` file, `commondir`, or `gitdir`. Under
`workspace-write` the `.git` directory stays writable but cannot be renamed
or replaced, and a stage refuses to start while its Git config,
`config.worktree`, or hooks entry is a symbolic link it could replace. The
router runs Git in the workspace outside the sandbox after
each stage, and Git runs commands its config and hooks name (fsmonitor,
filters, diff drivers). A stage refuses to start when a Git config file the
router reads, or the target of an `include.path` or `includeIf.*.path`,
lies in a path the stage may write. The router's own Git commands also pass
`-c core.fsmonitor=false -c core.hooksPath=/dev/null`. Operations that inspect
working-tree attributes, stage files, diff, apply patches, populate worktrees,
or launch `git difftool` run against a fixed, private sanitized `GIT_DIR`
config (requiring Git 2.26+) that excludes repo-local filters, diff/merge
drivers, and difftools so concurrent `.git/config` changes cannot inject
commands; it keeps repo-local Git LFS endpoint URLs and remote selection
(`lfs.url`, `remote.*.url`, `remote.*.lfsurl`, `remote.lfsdefault`,
`remote.lfspushdefault`, `branch.*.remote`). Router `git status` calls pass
`--ignore-submodules=dirty`, so Git never runs inside a submodule with that
submodule's own config; worktree mode checks each populated submodule with
its own sanitized Git directory instead. New
worktrees are checked for disabled smudge filters from the new worktree's own
config, and a fan-out patch apply is refused when a patched file uses one. A
three-way apply and its preview are refused when a patched file's `merge`
attribute names a repo-local `merge.<name>.driver`, or the file has no `merge`
attribute and a repo-local `merge.default` picks another driver than the
sanitized config does; the driver never runs. A
new worktree keeps the sparse-checkout settings and rules `git worktree add`
copied to it (Git 2.36 or later): files outside them are not written, and
only written files are checked for disabled smudge filters. When
filling a new worktree fails, or a run's candidate and delegate worktrees are
removed, the router removes those worktrees and their own records in the
project's repository (never another repository's); it never runs
`git worktree prune`. `model-router clean --worktrees` keeps a worktree
if a tracked file on disk uses a disabled repo-local clean or process
filter: Git cannot reliably tell whether that file is clean without the
filter. Files a sparse checkout leaves out do not count. Other
worktrees still go through an unforced `git worktree remove` with those
filters disabled. The sanitized `GIT_DIR` lives in a `tmp` directory inside
the router's socket directory, which stages cannot write. Partial clones
(`extensions.partialClone` or `remote.*.promisor`) and a repository-local
`lfs.storage` are refused; use a full clone and set `lfs.storage` globally.

A ship's commit and push run with the repository's own Git config, so its
plan names the repo-local entries that run a command, change where a push
goes, or change which server it trusts: `gpg.program`, `gpg.<format>.program`,
`gpg.ssh.defaultKeyCommand`, `core.sshCommand`, `core.askPass`,
`core.gitProxy`, `credential.helper`, `credential.<url>.helper`,
`url.<base>.insteadOf`, `url.<base>.pushInsteadOf`, `remote.<name>.pushUrl`,
`remote.<name>.proxy`, `remote.<name>.receivepack`,
`remote.<name>.uploadpack`, `remote.<name>.vcs`, a `remote.<name>.url` that
runs a remote helper (`ext::...`, or a `scheme://` Git does not handle
itself), every `http.*` and `protocol.*` key, `push.recurseSubmodules`,
`push.followTags`, `push.negotiate`, `push.pushOption`, and
`submodule.recurse`. A plan with
any of them always waits for confirmation, even with `confirm = false`.
A helper, proxy, or URL can hold a credential, so the plan and `plan.json`
name the keys only (`credential.helper`, `remote.*.pushurl`), never a value
or subsection. Read the values with `git config --show-scope --list`.
The plan's `tree` is the Git tree to commit. If an editor or a `before_ship`
hook changes that tree after preview, ship stops before committing. Generate
a new preview to approve the changed contents.
Confirming (`resume --advance`, `[a]` in the CLI or TUI, or the desktop app)
names the plan whose preview you saw, by the digest on its `Plan <digest>.`
line; a `plan.json` replaced since the preview is refused.
`plan.json` also keeps a digest of every repo-local entry (PBKDF2-HMAC-SHA256,
100,000 rounds, salted with the workspace path). The ship stops if that
digest differs before staging, before the commit, or before the push, so
any repo-local config change after the plan means planning again. After the
commit the ship updates the checkout's index (with repo-local filters turned
off, so a locked index stops it with nothing pushed) and moves the checkout
to the new branch, and only then pushes. Config an `includeIf.onbranch` rule
turns on for that branch is not what the plan recorded, so the push is
refused and the commit stays on the branch for you to push. The plan also
keeps a digest of the Git config of every scope, and the push is refused
when it differs on the new branch, which covers a rule in your own or the
system's config that applies to one branch and not the other. That digest
includes config your environment passes Git (`GIT_CONFIG_PARAMETERS`,
`GIT_CONFIG_COUNT`), so a `resume --advance` run with settings the plan did
not see asks you to confirm a new plan. The push
sends the scanned commit by its ID to the planned branch, with
`--no-follow-tags` and without pushing submodule commits (it only checks
them when your config asks for any submodule handling), and then records
the branch's upstream.
A push remote that only a legacy
`.git/remotes/<name>` or `.git/branches/<name>` file defines is refused,
since `git config` does not list it.
Worktree creation and shipping fail closed when affected files rely
on suppressed repo-local filters. A snapshot is refused if Git reports a
new or modified file that needs a disabled clean filter, rather than recording
unfiltered bytes. The filter comes from the working tree's `.gitattributes`
(the index's where there is none), as `git add` reads it. Even a
timestamp-only change can make Git reread a file.
Workflows with `protected_paths` or blocking `policies` fail before launch
when the pre-stage snapshot cannot be captured.

Snapshots skip files Git ignores, so for an ordinary stage `protected_paths`
also compares the ignored, untracked files that match its globs before the
harness, after it exits, and again after configured stage checks run. It
blocks the stage when one was added, changed, or removed, whatever made Git
ignore it (`.gitignore`, `.git/info/exclude`, `core.excludesFile`). It
reads each file's path, mode, and contents, a
symbolic link's target and, when the link stays inside the work tree, the
file it leads to, and the matching files inside an
ignored nested repository; it skips the router's own `.model-router`. A
glob such as `dir/**` therefore also covers ignored build output under
`dir`. Git lists the files
against the run's own snapshot index, so staging one in the checkout's index
does not hide it. Each read is limited to 64 MiB per matching ignored file
and 256 MiB in all; past that the stage stops. Keep large files out of
`protected_paths`. Anything Git warns
about while listing them (a directory it cannot read) also stops the stage.
Git walks each glob's literal leading directories only, so that applies
under those, and everywhere for a glob that starts with a wildcard.
`run.json` keeps only a PBKDF2 digest of them. A `before_stage` hook
runs after the first reading, so a hook that rewrites a protected ignored
file blocks its stage, as it does for a tracked one. Not covered, as for
tracked files: paths inside submodules, and names that differ only by case
on a case-insensitive filesystem.

Blocking `policies` govern what a run can ship or apply. Both take their
files from the snapshot trees, so a file Git ignores, however it came to be
ignored, is never shipped or applied, and is not scanned at the stage. `ship`
stages only its planned paths and scans them again before the commit.

A stage cannot reach a terminal host (see below), whose harness runs outside
the sandbox, through the usual socket directories: `$XDG_RUNTIME_DIR/model-router`,
`/run/user/<uid>/model-router`, `/tmp/model-router-<uid>`, and the temp
directory's `model-router-<uid>`. bubblewrap hides them; Seatbelt denies
connecting to or writing in them, and renaming the directories above them.
bubblewrap also hides each one at every other path its filesystem is mounted
at, read from `/proc/self/mountinfo`: under WSLg the runtime directory is
mounted at `/mnt/wslg/run/user/<uid>` as well.
An `mr` that ran with another `TMPDIR` or a custom `XDG_RUNTIME_DIR` put its
sockets elsewhere, which stay reachable, as does a socket directory first
created after the stage started.

On WSL, bubblewrap also hides `/run/WSL`, the directory of WSL's interop
sockets. A program that connects to one starts a Windows program (`cmd.exe`,
`powershell.exe`), which runs as the Windows user outside every sandbox
mount. With the directory hidden, a sandboxed stage cannot start one that
way; stages with the sandbox off still can.

bubblewrap hides the D-Bus session bus and the systemd user manager from a
sandboxed stage. Either runs commands outside the sandbox for whoever
connects: `systemd-run --user` over the bus, `systemctl --user` over the
manager's own socket. The bus socket is covered with `/dev/null`:
`/run/user/<uid>/bus`, `$XDG_RUNTIME_DIR/bus`, and each `unix:path=` socket in
`DBUS_SESSION_BUS_ADDRESS`. The manager's directory (`systemd` in the same
runtime directories) is hidden. Both are also hidden at every other path their
filesystem is mounted at. The rest of the runtime directory (Wayland, audio)
stays.

`sandbox_session_bus = true` keeps both for a stage, and needs trust in a
project config. A harness that keeps its login in the desktop keyring (Secret
Service: GNOME Keyring, KWallet) reaches it over the session bus and is
logged out without it. Where a keyring runs, that is Goose, Copilot CLI,
Cursor CLI, Antigravity, and Codex with `cli_auth_credentials_store =
"keyring"`. Set it for that stage, or give the harness a login that needs no
keyring (an API key variable, or its file-based credential store). `preview`
and `command.json` (`session_bus`) show a stage that keeps the bus.

The private `/tmp` also empties every other path the real `/tmp` is mounted
at: WSLg mounts the distribution's root again at `/mnt/wslg/distro`, where a
stage could reach the sockets in `/tmp` (another session bus, X11).

- Linux: [bubblewrap](https://github.com/containers/bubblewrap) (`bwrap`).
  macOS: `sandbox-exec` with a generated profile.
- No working backend: the stage fails before launch unless
  `sandbox_fallback = "warn"`.
- Interactive stages keep their terminal.
- `doctor` reports the backend; `preview` and the stage details show each
  stage's mode; `command.json` records backend and writable paths.
- Limits: harness state directories stay writable, so a harness can change its
  own settings. A project config replaces your global one, so set the sandbox
  there too.

## Delegation

A delegating stage's agent reaches the router only through its own turn's
broker ([delegation.md](delegation.md)).

- Each parent turn gets a new Unix socket and a 32-byte token file in a
  private 0700 directory (`model-router-orch` beside the terminal host's).
  The harness's `model-router __mcp-bridge` presents the token; one live
  connection per turn; both files are removed when the turn ends. The
  environment, argv, `mcp.json`, and previews hold only their paths.
- Every sandboxed stage has every orchestration directory hidden (bubblewrap
  tmpfs; Seatbelt denies reads, writes, and connects). A delegating turn gets
  back only its own socket and token file, after every deny. Other launches
  drop inherited `MODEL_ROUTER_ORCH_*` variables.
- Tasks always run in their own OS sandbox (`shared`: read-only; `worktree`:
  writable inside its worktree, Git's shared refs, hooks, and config
  read-only; `objects/` and its own `worktrees/<name>/` stay writable) and
  are refused when no backend works. A task, launched run, or schedule never
  exceeds its creator on write access, native permissions (`extra_args` or an
  escalating setting count as escalated), network, sandbox enforcement, or
  `sandbox_writable` paths outside the creator's.
- A worktree task's patch is sealed by the router after the task ends,
  hashed in `run.json`, re-checked against `protected_paths` and for `.git`
  or `.model-router` paths, and applied only by `task_apply`, with a journal
  that crash recovery settles.
- `delegation` and `[delegates.*]` need project trust and enter the run's
  approval digest; untrusted, they are ignored.
- Runs an agent launches get their own worktree, may not exceed the
  launcher's ceiling (router checks and a secret scanner count as unsandboxed
  commands), launch no runs or schedules, and count toward the launcher's
  budget. A ship stage in a run an agent or schedule created always asks for
  confirmation.
- Schedules fire only with an approval receipt in
  `<config dir>/schedule-approvals`, bound to everything the schedule would
  run; any edit, pause, or enable forgets it, and `trust --revoke` forgets
  them all. Sandboxed stages cannot write `<config dir>`.

## Secrets and redaction

- Provider keys are read from the variable named by `api_key_env` at launch;
  a run fails before starting if it is unset.
- `command.json` records variable names only; previews show `NAME=<redacted>`
  for every environment value.
- `base_url` with credentials, a query, or a fragment is rejected.
- Codex and OpenCode get injected providers under `model-router-NAME`, so no
  native key or login leaks into them; Aider and Goose launches drop
  inherited `OPENAI_*` variables.
- Task text, extra arguments, prompts, and logs are saved in run artifacts
  under `.model-router/` (git-ignored). Treat them as sensitive as your task.
- Unattended progress output strips terminal controls, including plain text
  and malformed events. Raw `stdout.log` is preserved; interactive PTY output
  remains terminal passthrough. Treat raw logs as untrusted terminal input.

## Task imports

GitHub URLs go through `gh` and its login; imports read only the named file,
issue, or PR. Other URLs are fetched without credentials. HTTPS may not
redirect to HTTP, and neither redirects nor DNS answers may reach loopback,
link-local (`169.254.0.0/16`, `fe80::/10`), or private (RFC 1918, `fc00::/7`)
addresses, unless the URL you typed has such an IP address or `localhost`
(or a `*.localhost` name) as its host. A public name that resolves to a
private address is refused.

## Process cleanup

- Each harness and router-run check runs in its own process group. When it
  ends, normally or not, the group gets SIGTERM, then SIGKILL after five
  seconds. Dev servers and watchers do not outlive the stage.
- On Linux, an unattended harness gets SIGTERM if `mr` dies. An interactive
  one lives in its terminal host, so it survives a crashed `mr`; the next `mr`
  reattaches to it. If the host itself dies, its closed PTY hangs the harness
  up, and the next `mr` stops whatever is left.
- Each attempt records its active harness or check process group (parallel
  workers first journal it in the run directory, so a crash while the
  scheduler is busy still leaves it); after a crash, the next `resume` stops
  any surviving group first. Discarding a fan-out
  round for a full retry retains its groups until recovery stops them.
- A process group ID can name an unrelated group after a reboot or a long
  gap, so each record also keeps the leader's start time (Linux: boot ID and
  `/proc/<pid>/stat` start ticks; macOS: `proc_pidinfo` start time) and a
  random marker every process in the group inherits as `MODEL_ROUTER_GROUP`.
  Recovery stops a live group only if its leader has the recorded start time
  or, once the leader has exited, a process in it carries the marker
  (`/proc/<pid>/environ`; on macOS `KERN_PROCARGS2`, which hides the
  environment of system binaries such as `/bin/sleep`). The check runs again
  just before SIGTERM and before SIGKILL, against the record, so a group
  that ends during the grace period and whose ID passes to another group is
  not killed. A narrow race remains between each check and its signal.
  An interactive harness's start time is read by its terminal host, which
  is its parent, before the host can reap it.
- A group that fails the check, and any group recorded by an earlier
  version, is left running and stays recorded in `run.json`
  (`retained_groups`): it may still be the run's harness editing the
  workspace. So does a group whose leader exits on SIGTERM leaving a member
  that proves nothing, as SIGKILL is skipped then. While one is alive the
  run launches nothing (`resume`, retry, advance, TUI continue, `fork`). A
  new run or rerun also stops if the group is found in saved history for
  the same Git worktree, including from a different `-C` subdirectory.
  Recovery checks the selected project directly, then searches sibling
  histories it can list and read. Runs in a separate worktree may start.
  Recovery uses the checkout locked when the earlier execution started,
  even if Git discovery now differs. For older records without that field,
  it checks the directories under the checkout, but treats a nested Git
  repository as separate unless the caller explicitly selects the outer one.
  It does not search unrelated filesystem paths when Git environment
  variables point a project outside a checkout at that checkout.
  Recovery's checkout scan reads regular `run.json` files and links that
  resolve to a regular file inside the same run directory.
  For a top-level run checkout in the normal `.model-router/worktrees/ID`
  location, recovery also checks the owning run's record. The external
  record is not checked for candidate or delegated worktrees, or when a
  symlink relocates the managed worktree outside that layout. Resume those
  runs from the owning project rather than starting a new run inside them.
  Outside Git, the guard is per project. The error names each group, why it
  could not be identified, and `kill -TERM -- -PGID`. Once the group has
  exited the record is dropped. From the directory that saved the run,
  `resume ID --release-groups` drops the records without signalling, for a
  group you have checked belongs to something else.
- Quitting the TUI (`q`) stops active runs. A running interactive stage stops
  too unless you choose to leave it running: its harness lives in a terminal
  host process (own session, private socket under `$XDG_RUNTIME_DIR` or the
  temp directory, mode 0700) that holds the run and workspace locks until an
  `mr` reattaches or the harness exits. The locks pass between `mr` and the
  host as open file descriptors over the socket, so no other run can take the
  checkout in between. If an attached `mr` dies, though, the host takes the
  locks back by path, and another run can take the checkout at that moment.
  Recovery skips its process group.
- In-place runs take `.model-router/workspace.lock` at the Git worktree root,
  including when `-C` names a subdirectory. A new run snapshots its baseline
  after acquiring that lock. Separate worktrees have separate locks; outside
  Git the lock is per project. Run state writes are atomic.

## Server

`serve --http` binds loopback only unless `--allow-remote`, needs a bearer
token, and only accepts projects under `--allow-root` paths. Server runs are
unattended only and cannot confirm ship stages. See [serve.md](serve.md#safety).
HTTP keeps connections that have not yet sent authenticated headers (at most
16) apart from authenticated ones (at most 32, of which at most 24 may be event
streams or `wait_run` calls so quick calls such as `cancel_run` and `run_status`
stay runnable): when
the pending queue is full, the oldest pending connection is cut off once it has
waited half a second (newer arrivals wait in the listen backlog until then), so
idle sockets cannot lock out a client that sends its headers promptly, and a
burst of clients is not cut off before its headers are read. A connection
leaves the pending queue as soon as its headers authenticate, so a body still
on the way is never cut off. Request headers are capped at 64 KiB (enforced
while reading each line) and bodies at 1 MiB, sharing a 10-second absolute read
deadline; authorization is checked before waiting for a request body.

MCP over stdio (`serve --mcp`) caps request lines at 2 MiB and concurrent
workers at 32 (`tools/call`, `resources/list`, `resources/read`,
`prompts/get`, and `completion/complete` each take one), of which at most 24
may be blocking `wait_run` calls. MCP over HTTP (`POST /mcp`) shares the HTTP
limits above, needs the same bearer token as every route, and refuses with
`403` any request whose `Origin` header is not `http(s)://` + `localhost`,
`127.0.0.1`, or `[::1]` with an optional port, so a page on another origin
cannot drive it through DNS rebinding.

## Protected paths and secret scanning

- Workflow `protected_paths` lists repository-relative globs (`*`, `**`, `?`).
  It is enforced for ordinary stages (the stage stops **blocked**), for fan-out
  candidates (the candidate stops **blocked** with its worktree retained), and
  again at candidate selection; `ship` and `apply` also refuse matching files.
- Applying a worktree run, choosing a fan-out candidate, and `ship` refuse any
  path with a `.git` or `.model-router` component, so a stage can't plant Git
  or router state in the checkout or a commit. Selection checks the files of
  the candidate's recorded tree, the one its applied patch is made from.
- Selection applies a patch the router makes again, in a temporary directory,
  from the candidate's recorded tree to the fan-out base, not the candidate's
  `changes.diff`, which sits in a directory the candidate could write. That
  file stays for review.
- `ship` commits the plan's message (`git commit-tree -F -`) and passes the
  PR body on stdin (`gh pr create --body-file -`). The saved
  `commit-message.txt` and `pr-body.md` are for review only.
- `ship` runs a built-in diff secret scanner (`secret_scan = true` by default)
  at plan time and again right before `git commit-tree`. It reads the full diff
  of the planned files only (no size cutoff; files Git treats as binary are
  read as text), checks added lines for private key blocks and
  AWS/GitHub/Anthropic/OpenAI/Slack/Stripe/Google tokens, lists at most 20 hits
  followed by `and N more`, and never prints secret values.
- Set `secret_scanner` (argument vector, no shell, e.g.
  `["gitleaks", "protect", "--staged"]`) to also run an external scanner in
  both phases. It runs with `cwd` = workspace, `{files}` = planned paths
  each prefixed with `./` (so none reads as an option),
  `MODEL_ROUTER_SHIP_FILES` = planned paths one per line (a name with a line
  break fails closed), none of the router's control-plane credentials, and `GIT_INDEX_FILE` = a private
  index containing `HEAD` plus the planned files as they are now, so `--staged`
  scanners see exactly what will be committed, in its own process group with
  `GIT_CONFIG_PARAMETERS` disabling hooks and fsmonitor. Your own index is
  never read or written; planning writes blob objects to Git's object database.
  Requires project trust and fails closed if missing or non-zero.

## Desktop login-shell probe

An app opened from the Dock or a launcher doesn't inherit your shell's `PATH`
or keys. The desktop app reads them by running your login shell once at
startup, as `$SHELL -ilc <script>` (else `/bin/zsh` or `/bin/bash`), and
again, without keys, when you click the sidebar's shell PATH line. This is
the one place a shell evaluates a command:

- The script is fixed: one `printf` per variable name. The names come from
  built-in lists (`PATH` and similar, harness auth variables, and built-in
  providers' `api_key_env`), and each must match `[A-Za-z_][A-Za-z0-9_]*`.
  Nothing from a repository, config file, task, or custom provider reaches it.
- Its output is parsed between sentinel markers and never run.
- It runs in its own session with stdin closed. After 5 s at startup (up to
  20 s on a sidebar click) its process group is killed, and the app falls
  back to the cached or inherited environment.
- Only non-secret variables (`PATH`, `HOMEBREW_*`, `XDG_*`, `DISPLAY`,
  locale, CA bundles) are cached, in `<config dir>/desktop-env-cache.json`
  (mode 0600). Keys stay in the app's memory.

Your login profile runs as it does when you open a terminal.

## Not enforced

Some guarantees depend on the harness or OS rather than the router itself:

| Area | What is not enforced by the router |
| --- | --- |
| Stage instructions | Prompt lines such as "do not modify code" are intent only; use `sandbox = "read-only"` (or `sandbox_default = "by-role"`) for OS enforcement. |
| Native harness permissions | Passing `--sandbox`, `--permission-mode`, etc. relies on the harness honoring its own flags. |
| Harness state directories | Under router sandboxing, harness config/cache directories stay writable so the CLI can run; a sandboxed harness could modify its own config. |
| Detached processes | The router sandbox has no PID namespace. A process a harness detaches into a new session outlives the stage's process group and keeps its sandbox permissions. |
| Local services | The router sandbox restricts files, not which local services a stage can talk to. bubblewrap hides the session bus and the systemd user manager's socket (see [Sandboxing](#sandboxing)); Seatbelt hides neither. Still reachable under both: the system bus, the accessibility bus (`at-spi/bus`), Wayland and audio sockets, SSH and GPG agents, the keyring daemon's control socket and other sockets in the runtime directory (such as snapd's session agent), a session bus on an abstract socket (`unix:abstract=`) unless `sandbox_network = false`, and one at an address `mr`'s environment does not name. A stage with `sandbox_session_bus = true` can have the systemd user manager run any command outside the sandbox (on WSL, Windows programs too). |
| Custom `TMPDIR` / `XDG_RUNTIME_DIR` | Terminal-host socket hiding covers standard runtime/temp socket paths; a concurrent `mr` launched with a custom `TMPDIR` or `XDG_RUNTIME_DIR` puts its sockets elsewhere. |
| Built-in secret scan | Pattern matching catches high-confidence token formats only; pair with an external `secret_scanner` (e.g. `gitleaks`) when broader coverage is required. |
| Unsandboxed delegating stages | With `sandbox = "off"`, any process of your user can read a running turn's token file and reach its broker, as it could anything else you run. |
| Non-streaming or unpriced spend caps | Unattended streaming harnesses (`codex-jsonl`, `claude-stream`, `pi`, `opencode`, `amp-stream`, `cursor-stream`) abort mid-stream on `on_exceed = "stop"` as soon as streamed usage exceeds a USD or token cap; interactive stages and harnesses that report usage only at exit check after the attempt completes. |
