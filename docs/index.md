# Documentation

| Doc | What it covers |
| --- | --- |
| [workflows.md](workflows.md) | Stages, roles, presets, graphs (`after`), best-of-N fan-out, handoffs, reviews and repairs, verification and checks, review summary, shipping, artifacts. |
| [tui.md](tui.md) | Every key by page, stage and harness editors, repository browser, task import, Runs, diff view, output search, sessions and takeover, notifications, themes, Vim motions. |
| [desktop.md](desktop.md) | Tauri v2 + Ghostty WASM desktop workspace (`desktop/`), `desktop-core`, login-shell env resolution, TUI ↔ Desktop PTY reattach, settings, in-app updates, dev/build commands, releases. |
| [harnesses.md](harnesses.md) | Built-in harnesses, model selection, providers (OpenRouter and others), permission settings, structured output, takeover, doctor, custom adapters. |
| [configuration.md](configuration.md) | Every config field with defaults, file locations and precedence, v1→v2 migration, preferences and trust files, environment variables. |
| [safety.md](safety.md) | Project trust, harness permissions, router sandbox, secrets and redaction, import network limits, process cleanup. |
| [cost.md](cost.md) | Cost sources and pricing, `cost`, budgets. |
| [automation.md](automation.md) | CLI reference for every subcommand and flag; stats; bench; serve summary. |
| [serve.md](serve.md) | `serve`: MCP and HTTP tools, client setup, concurrency, HTTP API and events. |
| [themes.md](themes.md) | Theme list, palette sources, Terminal theme. |
| [adapters.md](adapters.md) | Per-harness flag references, adding a harness, doctor internals, parser fixtures. |
| [delegation.md](delegation.md) | Delegation: a stage's agent delegating tasks to other harnesses, launching runs, and scheduling work; tools, lifecycle, isolation, limits, records. |

## Website

The [Model Router homepage](https://model-router.dev/) embeds the desktop app running on a recorded offline run (`desktop/demo/README.md`). Runs, clips, inspector tabs, the ship plan, Workflows, and Harnesses respond as in the app; starting, retrying, saving, or shipping shows a notice instead. It makes no model requests.

Click or tap the orb on the [Model Router homepage](https://model-router.dev/), or focus the hero logo and press Enter or Space to send a ripple around its surface. With reduced motion enabled, the orb stays still.
