# Desktop App

`desktop/` contains a Tauri v2 desktop application for `model-router` in its own
Cargo workspace (`desktop/Cargo.toml`), leaving the root CLI/TUI crate,
`Cargo.lock`, `cargo-dist`, and MSRV 1.88 unaffected. The desktop workspace
needs newer Rust: `desktop-core` 1.89 (`uuid`), `src-tauri` 1.94
(`tauri-plugin-dialog`). CI builds it on stable.

Both desktop crates disable the root library's default `tui` feature. They
still build the PTY and session code, but skip Ratatui and the CLI's shell
completions. Leave default features enabled to build or test the CLI.

## Architecture

- **`desktop/crates/desktop-core`**: UI-agnostic Rust backend linking the root
  `model-router` library directly (`model-router::session::SessionHub`,
  `model-router::process::StreamAttachment`, `engine`, `trust`, `ship`,
  `snapshot`, `doctor`, `stats`, `delegation::schedules`).
  - `shell_env.rs`: Login-shell `$PATH` and runtime env resolver for GUI
    launches (macOS `launchctl getenv PATH` + `LC_CTYPE=en_US.UTF-8`, Linux
    AppImage `/tmp/.mount_*` path stripping + D-Bus probing). Writes only
    non-secret runtime vars to `<config dir>/desktop-env-cache.json` (`0600`);
    provider API keys stay in memory only.
  - `pty_bridge.rs`: Wraps `StreamAttachment` with 2 ms output coalescing,
    sliding ACK credit control (8 chunks / 64 KiB, overflow resync at 8 MiB),
    and escape-sequence-safe `stdout.log` scrollback slicing.
  - `dev_server.rs` (`desktop-dev-server` binary): Loopback `127.0.0.1` HTTP +
    SSE + WebSocket server for browser development and offline visual QA.
- **`desktop/src-tauri`**: Thin Tauri v2 shell exposing typed IPC commands and
  `Channel` streams, native OS notifications (`notify::set_desktop_sink`),
  Dock/taskbar attention badges (cleared on focus), and strict CSP
  (`'wasm-unsafe-eval'` only for bundled `ghostty-vt.wasm`).
- **`desktop/src/`**: React 19 + TypeScript + Tailwind v4 frontend with an
  embedded `libghostty-vt` WASM + Canvas 2D terminal
  (`desktop/src/terminal/ghostty/`). Links in the terminal open with
  Cmd+click on macOS and Ctrl+click elsewhere; a plain click selects text.

## Screens

- **Sidebar**: project switcher, **New run** (`Cmd+N` on macOS, `Ctrl+N`
  elsewhere), and runs grouped as *Needs you*
  (interactive, awaiting confirmation, failed, blocked, or a live terminal),
  *Running*, and *Finished*. Workflows and Harnesses sit at the bottom with
  the login-shell `$PATH` status (click to check the shell again; changes
  apply after a restart). An unreviewed
  `.model-router.toml` shows *Project config needs your review*. Each run
  shows its task, status, and age; the timeline stays in the run view.
  Resting the pointer on a run (or focusing it) opens a card beside the
  sidebar with its task (up to eight lines), workflow, checkout or worktree, start time,
  span, tokens and cost, each stage's harness, model, attempts, and result,
  and its error or latest handoff. `Esc` closes it.
- **New run**: task (it takes the height the rest leaves), with
  attachments under it: **Files…** (`Cmd+U` on macOS, `Ctrl+U` elsewhere;
  native picker; files inside the project
  are saved relative to it), **Git repository…** (URL or local path, optional
  branch, tag, or commit and folder), files dropped on the task box, and files
  pasted into it (a screenshot, a copied file) as uploads. **Start run**
  copies them into the run (`Run::create_with_attachments`); see
  `docs/configuration.md#attachments` for limits. Then workflow, a
  forecast of the run as lanes (each enabled
  stage's median duration from this project's past runs with the same role,
  harness, and model; *new* where there is none, *you confirm* for Ship,
  *checks* for a checks-only stage), and a footer with the worktree option,
  **Preview commands** (`preview_run`, no model calls), and **Start run**
  (`Ctrl+Enter`).
- **Run**: a header with the task, workflow, span, tokens, and cost; a banner
  that states what the run needs and offers one primary action (go to
  terminal, continue to the next stage, retry, apply worktree, preview ship);
  then **lanes**: one row per stage (its label shows the model's provider
  logo), one clip per attempt on a time axis
  (**Tokens** sizes clips by token spend when the harnesses report usage).
  Repair passes draw an edge from the stage that sent work back; a notch marks
  each handoff; a striped clip marks a handoff check or ship confirmation
  waiting on you. While a run
  is live, a playhead moves and dashed forecast clips show when the remaining
  stages should land. Drag the ruler to scrub; **Replay** rebuilds the run
  from its first attempt. Below the lanes, the selected attempt's inspector:
  Terminal, Activity, Output (that attempt's section, or all of it), Changes
  (that stage's latest attempt, or the whole run's), and Handoff.
  Changes loads only the selected scope's patch while the tab is open.
- **Activity** (`AgentGraph.tsx`, `activity.ts`): the run as a flow graph,
  after [zoetrope](https://github.com/furkankly/zoetrope) (MIT; its approach,
  not its code). One column per enabled stage, one card per stage attempt or
  fan-out candidate: status, the tool running now (`⚒ name args`) or its last
  message, tool count, and tokens; up to three tool chips under it (`⚒ Read
  ×2 ✓`, `…` while running, `✗` when the latest call failed, `·` when no
  result says how it went: web searches and Codex MCP calls never get one).
  A stage with no attempt says why (skipped and its reason, reused by a
  fork, not started). Edges follow the workflow (`after`, else
  the stage before, through stages that are off; a fan-out's judge feeds the
  stages after it), into every attempt and out of each candidate's latest
  attempt before it, including candidates a rewind discarded; the edge
  into the agent working now moves, and the view scrolls to it. Clicking a
  card selects that attempt (in the lanes too; a candidate selects its
  stage) and lists its tool calls with results, messages, reasoning, and
  the summary of the handoff the router accepted from it (its
  `handoff.json`, once its record says it was accepted; for a ship attempt, its `ship.json` outcome or else its
  `plan.json` preview) beside the graph; a message shows a `<router-handoff>`
  block as written. Router checks show as `check` calls. The timeline
  under it has one position per output line, not wall time, with a sparkline
  of tool calls and a tick per attempt start: drag to see the run as it stood
  then (agents un-finish, counts fall), **Space** plays (about 8 s for any
  run), `[` `]` step between attempts, `g` or `End` (or **Live**) returns to
  the end. It reads every stage and candidate attempt's `stdout.log`
  (`get_run_activity`: the last 256 KiB each, opened beneath the run
  directory without following links) whichever process drove the run, and
  again while the run or an attempt is still going, or the run is pending
  (as it is while a transient retry waits out its delay): every second,
  slowing to every 8 s while nothing changes. When another process saved the run since
  the run view last read it (an attempt started or ended, or the run
  ended), the run view refreshes. A paused timeline
  holds its line as earlier attempts grow and old output leaves the 256 KiB
  tail. Limits: attempts replay one
  after another in the order they started, so overlapping attempts don't
  interleave; a result line names no call, so it answers the oldest call
  still waiting: calls that overlap, or one whose start left the tail while
  a later call waits, can swap results, and a result with no call waiting
  shows on its own; one whose output starts with `✗ ` reads as failed; a
  message's later lines in the same harness event belong to the message,
  even one that looks like a result;
  a run another process drives shows its working attempt as stopped, as
  the lanes do; interactive and text-only attempts show their lines
  without tool calls; delegation wake turns and handoff repair nudges are
  not shown.
- **Workflows**: per stage, one picker for harness, model, and effort (a
  harness rail with each harness's installed version, that harness's models
  read with the same catalog as **List models**, searchable, with
  `Use "<id>"` for a custom model ID, and the model's effort levels), plus
  **How it runs**, **Sandbox**, instructions with the same attachment
  controls (files and repositories only; a browser asks for a path), and
  on/off, saved with **Save
  workflow**. The picker shows each model's provider logo, matched from the
  model ID and then its provider (`ProviderLogo.tsx`), and each harness's
  maker in the rail and on the trigger; with no match it shows the first
  letter. The three settings sit side by side when the stage panel is at
  least 980 px wide, and the instructions take the remaining height. Picking a model on another harness clears the stage's effort and
  `harness_settings`, as the TUI does.
- **Harnesses**: `doctor` results with each harness maker's logo (the
  **Installed** tab counts installed harnesses), routing stats, and schedule approval.
  The app reads routing stats when you open **How models performed** and
  reuses them until the next Harnesses refresh. Windows at least 1500 px
  wide show the sandbox and tools details beside the table.
- **Settings** (`Cmd+,` / `Ctrl+,`, **Settings…** in the app menu, or the
  sidebar): General (show sidebar, width, updates), Project (folder, Git
  state, where workflows come from and are saved, trust review and revoke),
  Shell environment (login shell, `PATH` entries, check again), Keyboard
  shortcuts, and About (creator portrait and GitHub profile). `Esc` closes
  Settings.

The sidebar hides with `Cmd+B` (`Ctrl+B` elsewhere; also **View → Toggle
Sidebar** on macOS) and resizes by dragging its right edge, 220–480 px
(double-click resets to 264 px, dragging far past the minimum hides it).
Both persist in the webview's `localStorage` (`mr.sidebar`). Inside a
terminal `Ctrl` keys go to the harness; on macOS `Cmd` shortcuts (`Cmd+B`,
`Cmd+,`, `Cmd+N`, `Cmd+Q`) still reach the app, as in other Mac terminals.

On launch the app opens the first run that needs you, if any. Colours are the
Daydream dark palette (`desktop/src/styles/index.css`), with one clip colour
per harness; fonts are Geist and Geist Mono, bundled via `@fontsource` so the
CSP needs no remote font origins.

## Interactive TUI ↔ Desktop compatibility

Interactive stages continue to run inside `model-router`'s `__pty-host`
(`src/process/host.rs`). Detaching an interactive terminal in the desktop app
releases the session into `__pty-host` with its `flock` locks intact so `mr` in
a terminal can reattach to the exact same harness, and vice versa.

## Commands

```sh
just desktop-test        # clippy + tests for desktop-core, frontend tsc + vite build
just desktop-dev         # desktop-dev-server against examples/demo.toml (port 4789)
cd desktop && pnpm dev   # Vite dev UI on port 5173, proxying /api to 4789
cd desktop && pnpm tauri dev    # native Tauri v2 window (requires Linux WebKitGTK / macOS Xcode)
cd desktop && pnpm tauri build  # package .dmg (macOS) or .AppImage/.deb (Linux)
cd desktop && pnpm build:demo   # website demo on desktop/demo/fixture.json → site/dist/app
node desktop/demo/record.mjs    # re-record that fixture through desktop-dev-server (offline)
```

`desktop-dev-server` prints `Open http://127.0.0.1:5173/#token=<token>`:
open that URL. Every request needs the per-launch token (set
`MODEL_ROUTER_DESKTOP_TOKEN` to fix it; the server reads it before the
login-shell probe, overwrites its bytes in the environment block so
`/proc/<pid>/environ` no longer shows it, and removes it, so no child
inherits it; it is never accepted on the command line; `--ui-url` changes the printed
address). The server binds loopback only, refuses a non-loopback `Host` or
`Origin` with 403, sends no CORS headers, and the terminal WebSocket needs a
single-use ticket from `POST /api/ws-ticket`.

The desktop app resolves your login shell's environment (`PATH`, provider
key names) once at startup, before any thread starts. Clicking the shell
PATH line in the sidebar re-probes the shell and updates the cache for the next launch;
restart to use a changed environment.

Closing the window while runs or terminals are live asks first, and offers to
leave interactive harnesses running for `mr` to reattach. Quitting starts no
new run, cancels active ones (waiting up to 10 s, or 60 s more for a ship
stage), stops `before_ship` hooks of a ship in progress before its commit,
and waits up to 60 s for a commit, apply, or new run's worktree already being
written to finish. On macOS, Cmd+Q and the app menu's Quit ask the same way.
Quit from the Dock, and logging out, can't ask: they shut down the same way
and leave interactive harnesses running.

On Debian/Ubuntu Linux, building `src-tauri` requires:

```sh
sudo apt-get install -y libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev \
  libsoup-3.0-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev
```

## Updates

Installed release builds update themselves with `tauri-plugin-updater`,
reading `plugins.updater.endpoints` in `desktop/src-tauri/tauri.conf.json`
(`https://github.com/Tyru5/model-router/releases/latest/download/latest.json`)
and verifying each download against `plugins.updater.pubkey`.

- Checks 10 s after launch, then every 4 hours; **Check for Updates…** (app
  menu) and **Check for updates** (Settings → General) check now.
- A newer release downloads and installs in the background (Settings shows
  progress). The app then offers **Restart to update**; restarting stops runs
  as quitting does (asking first while runs or terminals are live). Without a
  restart the new version starts next launch.
- Only a manual check reports "up to date" or a failed check as a toast;
  automatic checks that can't read the feed log to stderr, show the error in
  Settings, and retry on the next cycle. A release that is found but fails to
  download, verify (a bad signature), or install shows an error toast either
  way, and nothing is installed.
- Only builds compiled with `MODEL_ROUTER_DESKTOP_UPDATES=1` check; the
  release workflow sets it when it has the signing key and the build is
  Developer ID signed. Debug builds, CI
  artifacts, local `pnpm tauri build`s, and builds with an empty `pubkey`
  don't check and say why in Settings. To test the updater locally, build
  with `MODEL_ROUTER_DESKTOP_UPDATES=1` and a `--config` that points
  `plugins.updater` at a local feed.

## Releases

Each `vX.Y.Z` GitHub release carries
`model-router-desktop-X.Y.Z-macos-universal.dmg` (Apple Silicon and Intel,
macOS 13+) and its `.sha256`. `.github/workflows/desktop-release.yml` builds
it after the dist `Release` workflow publishes the tag, so the CLI release
never waits on notarization. It checks the tag's `Cargo.toml` version matches,
builds with `pnpm tauri build --target universal-apple-darwin --bundles app,dmg`
at that version, uploads with `gh release upload --clobber`, and rewrites the
release notes' "Desktop app" section. To rebuild an existing release's assets,
run the workflow by hand (`gh workflow run desktop-release.yml -f
version=X.Y.Z`).

To cut a release from an up-to-date, clean `main`, run `just release
X.Y.Z-rc.N` (prerelease) or `just release X.Y.Z` (`scripts/release.py
prepare`). It lists what changed since the previous tag (the latest stable tag
for a stable release, the latest tag for a prerelease): pull requests merged
in that range, from GitHub's release notes API (`POST
/repos/{owner}/{repo}/releases/generate-notes`, as `gh release create
--generate-notes` uses), and commits pushed straight to `main`. It bumps
`Cargo.toml`, `Cargo.lock`, and `desktop/Cargo.lock`, and sets the desktop
app's versions (`desktop/src-tauri/tauri.conf.json`, `desktop/package.json`,
and its crates) to the release; a stable version also
moves CHANGELOG's `[Unreleased]` section under `## [X.Y.Z] - <date>`, updates
its compare links, and adds the release to `site/index.html` with a headline
and paragraph made from those changes (`--headline`, `--notes` override them).
It commits `Prepare vX.Y.Z release`, makes an annotated tag, and asks before
pushing `main` and the tag. It then waits for dist to publish the release and
adds a "What's Changed" section (pull requests, commits, new contributors,
full changelog link) above dist's install instructions; `just release-notes
X.Y.Z` writes or refreshes it later (`--print` previews it). `just
release-verify X.Y.Z` checks the release has the CLI archives, that section,
and the DMG, that the DMG matches its `.sha256`, that the notes say it is
notarized, and for a stable release that `latest.json` points at its signed
`.app.tar.gz`; on macOS it also runs `stapler validate`, `spctl`, and `codesign`
on the DMG and the app.

Signing uses the same secret names as Agendex. With none set, the app is
ad-hoc signed and the notes say how to open it. A partial set fails the run.
`scripts/setup-macos-signing.sh` walks through setting them (with `gh`) from
the `.p12` and `.p8` files, and checks the certificate's password on macOS.
It also generates the updater key (below) at
`~/.tauri/model-router-updater.key` with `tauri signer generate`, or reuses
that file after checking its password, sets both updater secrets, and writes
the `.pub` contents into an empty `plugins.updater.pubkey` in
`desktop/src-tauri/tauri.conf.json` for you to commit.

| Secret | Value |
| --- | --- |
| `CSC_LINK`, `CSC_KEY_PASSWORD` | base64 Developer ID Application `.p12` and its password |
| `APPLE_API_KEY`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` | base64 App Store Connect `.p8`, its key ID, issuer ID (notarization) |
| or `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` | Apple ID notarization instead of the API key |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | updater key file contents (as `tauri signer generate` writes it) and its password |

The app updates itself (`tauri-plugin-updater`) from
`https://github.com/Tyru5/model-router/releases/latest/download/latest.json`
(`plugins.updater.endpoints`) and installs only updates whose signature
verifies against `plugins.updater.pubkey`; with an empty pubkey it doesn't
check and says why in Settings. With `TAURI_SIGNING_PRIVATE_KEY` set and a
Developer ID signed build, the workflow builds with
`bundle.createUpdaterArtifacts` and `MODEL_ROUTER_DESKTOP_UPDATES=1` and adds
`model-router-desktop-X.Y.Z-macos-universal.app.tar.gz`, its `.sig` and
`.sha256`, and `latest.json` (Tauri's static feed: `version`, `notes`,
`pub_date`, and `darwin-aarch64`/`darwin-x86_64` entries that both point at
the universal archive). `latest.json` is uploaded after the archive and
signature, so the feed never names a missing file. The CLI release is
already the latest release while this workflow runs, so until it uploads
`latest.json` (or if it fails) the feed URL returns 404 and installed apps
find no update; manual checks report the error. GitHub's
`/releases/latest/` alias skips prereleases, so `vX.Y.Z-rc.N` feeds never
reach installed apps. With no key the run warns and ships no updater assets,
and an ad-hoc signed run (no Apple signing secrets) ships none either, so
installed Developer ID apps never update to an ad-hoc build;
a key with an empty pubkey at the tag fails the run; a pubkey with no key
warns that installed apps won't see the release; a tag whose
`tauri.conf.json` has no `plugins.updater` warns and ships none. Losing the
key or its password means installed apps can't update until users reinstall
from a DMG built with a new public key.

Tauri signs, notarizes, and staples the `.app`; the workflow then notarizes
and staples the DMG and checks both slices with `lipo` and the signature with
`codesign`/`spctl`. Builds set `TAURI_BUNDLER_DMG_IGNORE_CI=true` (with
`CI=true` Tauri skips the Finder DMG layout), and the release job mounts the
DMG to check it has `.DS_Store` and `.background/`. Windows is not built: the
engine is Unix-only.
