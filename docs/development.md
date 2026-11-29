# Development

Requires Rust 1.85+. Python 3 and [`uv`](https://docs.astral.sh/uv/) for the
demo and terminal smoke tests. [`just`](https://just.systems) wraps the
common commands.

## Offline demo

Uses Python 3 and a mock harness; sends no model requests. From the repo root:

```sh
cargo run -- --config examples/demo.toml
cargo run -- --config examples/demo.toml run --task 'Exercise the handoff'
cargo run -- --config examples/demo.toml run --task 'Exercise repairs' --with-review
```

## Checks

```sh
just lint            # cargo fmt --check; clippy -D warnings
just test            # cargo test --locked
just smoke           # build, then every terminal smoke test
just smoke detach    # one smoke test
just release-dry-run # dist plan + host build (needs cargo-dist)
```

Smoke tests (`scripts/smoke_*.py`) drive the real binary in PTYs with `pyte`
and offline fixtures; screen captures go to `.model-router/qa/`. They wait on
frames via `MODEL_ROUTER_FRAME_MARKER`/`MODEL_ROUTER_FRAME_FILE` rather than
sleeping.

| Script | Covers |
| --- | --- |
| `smoke_tui` | PTYs, text editing, Unicode paste, resize, disabled review, interactive completion, history, terminal cleanup |
| `smoke_repos` | Repository browser: navigation, filtering, recent projects, config loading, autosave, invalid paths/config |
| `smoke_imports` | File browsing, text and GitHub URLs, editable previews, append/replace, cancellation, errors (local HTTP server, mock `gh`) |
| `smoke_stages` | Stage presets, editing, ordering, optional reviews, persistence, interactive verification handoffs |
| `smoke_themes` | All 14 themes, cancellation, restart, repo switching, invalid preferences |
| `smoke_harness_settings` | Per-stage isolation, permission arguments, conflicts, model browsing, persistence |
| `smoke_startup` | Animation, skip/bypass, resize, interrupt cleanup; records `.model-router/qa/startup.gif` |
| `smoke_tour` | First-launch tour from Harnesses to a completed demo run, `F1`, no reopen once finished, the one-time `F1` line for earlier users. Other smoke tests write `tour.json` so the tour stays closed (`Terminal(tour=True)` opts in) |
| `smoke_detach` | Detach and reattach of interactive sessions, including leaving one running after `mr` exits and reattaching from a new `mr` |
| `smoke_review` | Diff view: file list, hunk/file jumps, search, `$PAGER`/`$VISUAL` hand-offs |
| `smoke_delegation` | A delegating stage's task line on the Runs page; cancelling the stage cancels its task (skipped without bubblewrap or sandbox-exec) |
| `smoke_shutdown` | Shutdown and terminal loss |

`scripts/capture_harness_output.py` captures real harness output into
`tests/fixtures/harness-output/` ([parser fixtures](adapters.md#parser-fixtures)).

## CI

`.github/workflows/ci.yml` on every PR and push to `main`: formatting, clippy,
`cargo test` on Linux and macOS, Rust 1.85 MSRV check, smoke tests on Linux
and macOS, and a dependency audit. Failed smoke runs upload screen captures.

Adapter flags were checked against installed CLI help or official docs;
automated tests use mocks. Live authenticated runs against every harness have
**not** been performed. Project verification log:
[verification.md](verification.md).

## Releases

cargo-dist builds Linux (x86_64/aarch64, static musl) and macOS
(x86_64/arm64) archives, a shell installer, and a Homebrew formula when a
`vX.Y.Z` tag is pushed. Release notes come from that version's section of
[CHANGELOG.md](../CHANGELOG.md).

Each release has `model-router-installer.sh`, which picks the archive for the
machine, checks its SHA-256, and installs `model-router` and an `mr` link into
`$CARGO_HOME/bin` (default `~/.cargo/bin`). `MODEL_ROUTER_INSTALL_DIR=DIR` installs
to `DIR/bin` and `MODEL_ROUTER_NO_MODIFY_PATH=1` leaves shell profiles alone.
This URL always serves the newest stable release's installer:

```text
https://github.com/Tyru5/model-router/releases/latest/download/model-router-installer.sh
```

## Website

`site/` is the landing page at `https://model-router.dev`: one static
`index.html` plus its icons and three painting backgrounds (`delta.jpg` behind
the hero, `channels.jpg` behind screenshots, `estuary.jpg` behind the closing
cards). `npm ci && npm run build` in `site/` (`build.mjs`, Node 20+) copies those to
`site/dist/` and renders every `docs/*.md` into `dist/docs/` with the
`docs.html` template (highlight.js colors `sh`, `toml`, `json`, and `markdown`
fences at build time; other fences stay plain), so `docs/workflows.md` is served at `/docs/workflows`
and `docs/index.md` at `/docs`. Links between docs keep their GitHub heading
anchors; links to other repository files go to GitHub. A new docs page must be
added to the sidebar groups in `build.mjs`, or the build fails. Preview with
`npx serve site/dist`. Both pages have a dark theme: an inline `<head>` script
sets `data-theme` on `<html>` from the saved choice (`localStorage` key
`theme`) or the system setting, and the header button toggles and saves it.
The same script sets the browser toolbar colour (`theme-color`) and the
button's `aria-pressed` to match.
`icon.svg` (64×64 viewBox) is the source of the project icon: a task node,
three braided routes, and a teal result node on an ink tile. The headers of
both pages inline the same SVG. `docs/assets/model-router-icon.png` (1024, the
README logo), `favicon.ico` (16/32/48), `favicon-32x32.png`, and the
`site.webmanifest` icons (`icon-192.png`, `icon-512.png`) are rendered from it
with `rsvg-convert`; `icon.png` (180) is the Apple touch icon, rendered from
the same mark on a square tile. `og.png` (1200×630) is the Open Graph and
Twitter card image. The Vercel
project `model-router` (team Tirus) is linked to this repository with root
directory `site`; `site/vercel.json` sets the build command, the `dist` output,
clean URLs, and an ignore command that skips a deploy when nothing in `site/`
or `docs/` changed since the branch's last successful deployment
(`VERCEL_GIT_PREVIOUS_SHA`; the previous commit on a branch's first deploy).
The build reads `../docs`, which needs the project's "include files outside
the root directory" setting (on). A push to `main` that changes `site/` or
`docs/` in any of its commits deploys to production, and other branches get
preview deployments. The domain is
registered through Vercel and uses Vercel DNS; `www.model-router.dev`
redirects (308) to the apex. The page's install command uses the GitHub release
installer.

## Amp orbs

`.agents/setup` prepares fresh orbs: stable Rust (rustfmt, clippy), Rust 1.85,
Python 3.12, `uv`, `just`, Ruff, bubblewrap (so sandbox tests run); caches
smoke-test dependencies; fetches `Cargo.lock` dependencies; warms debug/test
and MSRV builds. Re-runs reuse installed tools. `.agents/resume` only checks tools are present. Neither
authenticates harnesses or sends model requests.

## Design references

- [spec.md](spec.md): build specification and acceptance checks.
- [design-interview.md](design-interview.md): confirmed product decisions.
- [adapters.md](adapters.md): per-harness references, adding a harness, doctor, fixtures.
