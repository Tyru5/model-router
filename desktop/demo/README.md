# Website demo

The homepage hero embeds the real desktop frontend (`desktop/src`), built with
`pnpm build:demo` (Vite mode `demo`) into `site/dist/app/`. In that build
`src/api/demoTransport.ts` replaces the Tauri and HTTP transports and answers
from `fixture.json`: reading runs, clips, output, activity, handoffs, changes, the ship
plan, Workflows, and Harnesses works as in the app, and anything that would
start, change, or ship something shows a toast instead. Other builds drop the
fixture. `site/build.mjs` runs the demo build.

`fixture.json` is recorded, not written by hand. `record.mjs` copies
`payments-api/` to a scratch Git repository, trusts `model-router.toml` as its
project config, starts `desktop-dev-server` on it, and runs three tasks through
the backend:

- Make refunds idempotent (Quick fix): complete.
- Upgrade the Stripe SDK (Quick fix): Implement fails with a 529.
- Webhook retries ignore Retry-After (Feature development): Review asks for
  the 10-minute cap and HTTP-date support, a repair pass adds both, and Ship
  waits for confirmation.

Every adapter runs `harness.py`, which edits the scratch repository, prints
Claude stream-json events with usage, and writes the handoff. No model is
called. The recorder then saves each read-only response the UI asks for and
replaces scratch paths with `/Users/you/...`. It runs the backend with a bare
`PATH` and a no-login shell, so Harnesses lists only the demo adapters.

To record again after changing the app's API, the harness script, or the
seed repository:

```sh
cargo build --locked
cargo build --manifest-path desktop/Cargo.toml -p desktop-core --bin desktop-dev-server --locked
node desktop/demo/record.mjs
cd desktop && pnpm build:demo
```

The demo shifts recorded timestamps to just before the page loads and stops
its clock there, so ages read as recent and the waiting Ship clip doesn't grow.
