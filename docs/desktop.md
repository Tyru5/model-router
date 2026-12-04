# Desktop App

`desktop/` contains a Tauri v2 desktop application for `model-router` in its own
Cargo workspace (`desktop/Cargo.toml`), leaving the root CLI/TUI crate,
`Cargo.lock`, `cargo-dist`, and MSRV 1.88 unaffected. The desktop workspace
needs newer Rust: `desktop-core` 1.89 (`uuid`), `src-tauri` 1.94
(`tauri-plugin-dialog`). CI builds it on stable.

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
- **New run**: task, workflow, a forecast of the run as lanes (each enabled
  stage's median duration from this project's past runs with the same role,
  harness, and model; *new* where there is none, *you confirm* for Ship,
  *checks* for a checks-only stage),
  worktree option, **Preview commands** (`preview_run`, no model calls), and
  **Start run** (`Ctrl+Enter`).
- **Run**: a header with the task, workflow, span, tokens, and cost; a banner
  that states what the run needs and offers one primary action (go to
  terminal, continue to the next stage, retry, apply worktree, preview ship);
  then **lanes**: one row per stage, one clip per attempt on a time axis
  (**Tokens** sizes clips by token spend when the harnesses report usage).
  Repair passes draw an edge from the stage that sent work back; a notch marks
  each handoff; a striped clip marks a handoff check or ship confirmation
  waiting on you. While a run
  is live, a playhead moves and dashed forecast clips show when the remaining
  stages should land. Drag the ruler to scrub; **Replay** rebuilds the run
  from its first attempt. Below the lanes, the selected attempt's inspector:
  Terminal, Output (that attempt's section, or all of it), Changes (that
  stage's latest attempt, or the whole run's), and Handoff.
- **Workflows**: per-stage harness, model (catalog suggestions after
  **List models** on Harnesses), mode, sandbox, instructions, and on/off,
  saved with **Save workflow**.
- **Harnesses**: `doctor` results, routing stats, and schedule approval.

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
`Cargo.toml`, `Cargo.lock`, and `desktop/Cargo.lock`; a stable version also
moves CHANGELOG's `[Unreleased]` section under `## [X.Y.Z] - <date>`, updates
its compare links, and adds the release to `site/index.html` with a headline
and paragraph made from those changes (`--headline`, `--notes` override them).
It commits `Prepare vX.Y.Z release`, makes an annotated tag, and asks before
pushing `main` and the tag. It then waits for dist to publish the release and
adds a "What's Changed" section (pull requests, commits, new contributors,
full changelog link) above dist's install instructions; `just release-notes
X.Y.Z` writes or refreshes it later (`--print` previews it). `just
release-verify X.Y.Z` checks the release has the CLI archives, that section,
and the DMG, that the DMG matches its `.sha256`, and that the notes say it is
notarized; on macOS it also runs `stapler validate`, `spctl`, and `codesign`
on the DMG and the app.

Signing uses the same secret names as Agendex. With none set, the app is
ad-hoc signed and the notes say how to open it. A partial set fails the run.
`scripts/setup-macos-signing.sh` walks through setting them (with `gh`) from
the `.p12` and `.p8` files, and checks the certificate's password on macOS.

| Secret | Value |
| --- | --- |
| `CSC_LINK`, `CSC_KEY_PASSWORD` | base64 Developer ID Application `.p12` and its password |
| `APPLE_API_KEY`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` | base64 App Store Connect `.p8`, its key ID, issuer ID (notarization) |
| or `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` | Apple ID notarization instead of the API key |

Tauri signs, notarizes, and staples the `.app`; the workflow then notarizes
and staples the DMG and checks both slices with `lipo` and the signature with
`codesign`/`spctl`. Windows is not built: the engine is Unix-only.
