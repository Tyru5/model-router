#!/usr/bin/env node
// Records the website demo's fixture: runs three tasks through the real
// desktop backend (desktop-dev-server) against a scratch copy of
// desktop/demo/payments-api, with desktop/demo/harness.py as every harness,
// then saves every read-only API response the UI asks for to
// desktop/demo/fixture.json. No model requests. See desktop/demo/README.md.
//
//   cargo build --locked
//   cargo build --manifest-path desktop/Cargo.toml -p desktop-core --bin desktop-dev-server --locked
//   node desktop/demo/record.mjs

import { execFileSync, spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..", "..");
const scratch = realpathSync(mkdtempSync(join(tmpdir(), "mr-demo-")));
const project = join(scratch, "payments-api");
const configDir = join(scratch, "config");
const token = "website-demo-recording-token";
const port = 4790 + Math.floor(Math.random() * 200);
// A bare environment: Harnesses shows only what the demo adapters need,
// not whatever happens to be installed on the recording machine.
const home = join(scratch, "home");
const env = {
  HOME: home,
  PATH: "/usr/bin:/bin",
  LANG: "C.UTF-8",
  MODEL_ROUTER_CONFIG_DIR: configDir,
};

// Shown in place of the scratch paths.
const DEMO_HOME = "/Users/you";
const DEMO_PROJECT = `${DEMO_HOME}/src/payments-api`;

const git = (...args) => execFileSync("git", args, { cwd: project, env });

mkdirSync(home);
// The backend probes the login shell for PATH, which /etc/profile would
// widen to the recording machine's own installs. This "shell" runs the probe
// without a login, so PATH stays as set above.
mkdirSync(join(home, "bin"));
writeFileSync(join(home, "bin", "sh"), '#!/bin/sh\n[ "$1" = -ilc ] && shift\nexec /bin/sh -c "$1"\n', { mode: 0o755 });
env.SHELL = join(home, "bin", "sh");
// Ship commits only as a configured Git identity.
writeFileSync(join(home, ".gitconfig"), "[user]\n\tname = You\n\temail = you@example.com\n");
cpSync(join(here, "payments-api"), project, { recursive: true });
cpSync(join(here, "harness.py"), join(project, ".model-router", "demo-harness.py"));
writeFileSync(
  join(project, ".model-router.toml"),
  readFileSync(join(here, "model-router.toml"), "utf8").replaceAll("{harness}", ".model-router/demo-harness.py"),
);
git("init", "-q", "-b", "main");
git("add", "-A");
git("commit", "-qm", "Initial payments API");
execFileSync(join(repo, "target/debug/model-router"), ["-C", project, "trust", "--yes"], { env, stdio: "ignore" });

const server = spawn(
  join(repo, "desktop/target/debug/desktop-dev-server"),
  ["--project", project, "--addr", `127.0.0.1:${port}`],
  { cwd: project, env: { ...env, MODEL_ROUTER_DESKTOP_TOKEN: token }, stdio: ["ignore", "ignore", "inherit"] },
);
const stop = () => {
  server.kill("SIGTERM");
  rmSync(scratch, { recursive: true, force: true });
};
process.on("exit", stop);

async function cmd(name, payload = {}) {
  const resp = await fetch(`http://127.0.0.1:${port}/api/cmd/${name}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: `Bearer ${token}` },
    body: JSON.stringify(payload),
  });
  const data = await resp.json();
  if (!resp.ok) throw new Error(`${name}: ${data.error ?? resp.status}`);
  return data;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitForServer() {
  for (let i = 0; i < 100; i++) {
    try {
      const resp = await fetch(`http://127.0.0.1:${port}/api/health`, { headers: { Authorization: `Bearer ${token}` } });
      if (resp.ok) return;
    } catch {}
    await sleep(200);
  }
  throw new Error("desktop-dev-server did not start");
}

async function run(workflow, task) {
  const started = await cmd("start_run", { project, workflow, task, worktree: false, attachments: [] });
  const id = started.run.id;
  for (;;) {
    await sleep(500);
    const detail = await cmd("get_run", { project, run_id: id });
    if (!detail.active) {
      console.log(`${id}  ${detail.run.status}  ${task.slice(0, 60)}`);
      return id;
    }
  }
}

await waitForServer();
await cmd("open_project", { project });

// Oldest first: the sidebar lists the newest at the top.
await run("Quick fix", "Make POST /refunds idempotent: accept an Idempotency-Key header and replay the first response for 24 hours.");
git("add", "-A");
git("commit", "-qm", "Make refunds idempotent");
await run("Quick fix", "Upgrade the Stripe SDK to v12 and fix the breaking changes.");
const main = await run("Feature development", "Webhook retries ignore the Retry-After header. Respect it, cap at 10 minutes, add a test.");

const calls = {};
const save = async (key, name, payload) => {
  try {
    calls[key] = await cmd(name, { project, ...payload });
  } catch (err) {
    calls[key] = { error: String(err.message ?? err) };
  }
};

await save("health", "list_recent_projects", {});
calls.health = { ok: true, default_project: project, version: JSON.parse(readFileSync(join(repo, "desktop/package.json"), "utf8")).version };
await save("list_recent_projects", "list_recent_projects", {});
await save("open_project", "open_project", {});
await save("list_runs", "list_runs", {});
await save("shell_env_status", "shell_env_status", {});
await save("doctor", "doctor", {});
await save("get_stats", "get_stats", { all_projects: false });
await save("get_stats:all", "get_stats", { all_projects: true });
await save("list_schedules", "list_schedules", {});
await save("quit_status", "quit_status", {});
await save(`ship_plan:${main}`, "ship_plan", { run_id: main });
for (const wf of calls.open_project.settings.workflows) {
  await save(`preview_run:${wf.name}`, "preview_run", { workflow: wf.name, task: "<your task>" });
}
const harnesses = new Set(calls.open_project.settings.workflows.flatMap((wf) => wf.stages.map((s) => s.harness).filter(Boolean)));
for (const harness of harnesses) await save(`refresh_catalog:${harness}`, "refresh_catalog", { harness });
for (const item of calls.list_runs) {
  const id = item.summary.id;
  await save(`get_run:${id}`, "get_run", { run_id: id });
  await save(`get_handoffs:${id}`, "get_handoffs", { run_id: id });
  await save(`get_run_activity:${id}`, "get_run_activity", { run_id: id });
  await save(`get_run_diff:${id}:`, "get_run_diff", { run_id: id, stage_id: null });
  for (const stage of calls[`get_run:${id}`].run.workflow.stages) {
    await save(`get_run_diff:${id}:${stage.id}`, "get_run_diff", { run_id: id, stage_id: stage.id });
  }
}

const json = JSON.stringify({ project: DEMO_PROJECT, recorded_at: new Date().toISOString(), calls }, null, 1)
  .replaceAll(project, DEMO_PROJECT)
  .replaceAll(configDir, `${DEMO_HOME}/.config/model-router`)
  .replaceAll(home, DEMO_HOME)
  .replaceAll(scratch, `${DEMO_HOME}/tmp`);
writeFileSync(join(here, "fixture.json"), json + "\n");
console.log(`desktop/demo/fixture.json: ${Object.keys(calls).length} responses, ${(json.length / 1024).toFixed(0)} KiB`);
process.exit(0);
