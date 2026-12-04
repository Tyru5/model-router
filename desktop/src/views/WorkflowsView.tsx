import { useEffect, useRef, useState } from "react";
import { Save } from "lucide-react";
import type { StageConfig, WorkflowConfig } from "../api/types";
import { StageChannel } from "../components/StageChannel";
import { stageCell } from "../runStatus";
import { useAppStore } from "../store/useAppStore";

const SANDBOX: [string, string][] = [
  ["by-role", "By role: read-only for research, planning, review, and summary"],
  ["off", "Off: the harness's own permissions apply"],
  ["read-only", "Read-only: no file writes"],
  ["workspace-write", "Workspace write: writes only inside the project"],
];

export function WorkflowsView() {
  const { activeProject, selectedWorkflowName, setSelectedWorkflow, saveWorkflow, catalogs, busy, notify } = useAppStore();
  const workflows = activeProject?.settings.workflows ?? [];
  const current = workflows.find((w) => w.name === selectedWorkflowName) ?? workflows[0] ?? null;

  const [draft, setDraft] = useState<WorkflowConfig | null>(current ? structuredClone(current) : null);
  const [selected, setSelected] = useState(0);
  const [dirty, setDirty] = useState(false);

  // Trusting the config reveals sections the draft was loaded without;
  // saving the old draft would drop them.
  const trusted = activeProject?.project.trusted;
  const path = activeProject?.project.path;
  const last = useRef({ path, trusted });
  useEffect(() => {
    // Only trusting this project's config, not saving or switching project.
    if (last.current.path === path && last.current.trusted === false && trusted === true && dirty) {
      notify("info", "Reloaded the workflow with the trusted config. Your unsaved edits were discarded.");
    }
    last.current = { path, trusted };
    setDraft(current ? structuredClone(current) : null);
    setSelected((i) => Math.min(i, Math.max(0, (current?.stages.length ?? 1) - 1)));
    setDirty(false);
  }, [current?.name, path, trusted]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!activeProject) {
    return (
      <div className="mr-empty">
        <h2>Open a project first</h2>
        <p>Workflows belong to a project.</p>
      </div>
    );
  }
  if (!draft) {
    return (
      <div className="mr-empty">
        <h2>No workflows yet</h2>
        <p>
          Add one to <code>.model-router.toml</code> or your global settings. See the configuration docs.
        </p>
      </div>
    );
  }

  const stage = draft.stages[selected];
  const update = (patch: Partial<StageConfig>) => {
    setDraft((prev) =>
      prev ? { ...prev, stages: prev.stages.map((s, i) => (i === selected ? { ...s, ...patch } : s)) } : prev,
    );
    setDirty(true);
  };
  const enabled = stage?.enabled !== false;
  const models = catalogs[stage?.harness ?? ""]?.models ?? [];

  return (
    <div className="mr-form" style={{ maxWidth: "none" }}>
      <header className="mr-head">
        <div className="mr-crumb">{activeProject.project.name}</div>
        <h1>Workflows</h1>
        <p>Pick which harness and model each stage uses. Changes apply to runs you start after saving.</p>
      </header>

      {workflows.length > 1 && (
        <div className="mr-cards" role="radiogroup" aria-label="Workflow">
          {workflows.map((w) => (
            <button
              type="button"
              role="radio"
              key={w.name}
              aria-checked={w.name === draft.name}
              className="mr-card-choice"
              onClick={() => {
                if (!dirty || window.confirm("Discard unsaved changes?")) setSelectedWorkflow(w.name);
              }}
            >
              <b>{w.name}</b>
              <small>{w.stages.length} stages</small>
            </button>
          ))}
        </div>
      )}

      <div className="mr-boxed">
        <StageChannel
          stages={draft.stages}
          cells={draft.stages.map((s) => stageCell(s))}
          selected={selected}
          onSelect={setSelected}
          hideState
        />
      </div>

      {stage && (
        <section className="mr-boxed" aria-label={`${stage.name} settings`}>
          <div className="mr-pane-head" style={{ padding: "8px 18px" }}>
            <span>
              {stage.name} <span className="mr-faint">· {stage.role}</span>
            </span>
            <label className="mr-switch-row">
              <span className="mr-slate" style={{ fontWeight: 500 }}>
                {enabled ? "On" : "Off"}
              </span>
              <span
                role="switch"
                tabIndex={0}
                aria-checked={enabled}
                aria-label={`Use the ${stage.name} stage`}
                className="mr-switch"
                onClick={() => update({ enabled: !enabled })}
                onKeyDown={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    update({ enabled: !enabled });
                  }
                }}
              />
            </label>
          </div>
          <div className="mr-inspector">
            <label className="mr-field">
              <span className="mr-field-label">Harness</span>
              <input
                className="mr-input is-mono"
                value={stage.harness}
                onChange={(e) => update({ harness: e.target.value })}
              />
            </label>
            <label className="mr-field">
              <span className="mr-field-label">Model</span>
              <input
                className="mr-input is-mono"
                value={stage.model}
                list={models.length ? "mr-model-options" : undefined}
                onChange={(e) => update({ model: e.target.value })}
              />
              {models.length > 0 && (
                <datalist id="mr-model-options">
                  {models.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.label}
                    </option>
                  ))}
                </datalist>
              )}
            </label>
            <label className="mr-field">
              <span className="mr-field-label">How it runs</span>
              <select
                className="mr-select"
                value={stage.mode ?? "unattended"}
                onChange={(e) => update({ mode: e.target.value })}
              >
                <option value="unattended">On its own</option>
                <option value="interactive">With you, in a terminal</option>
              </select>
            </label>
            <label className="mr-field">
              <span className="mr-field-label">Sandbox</span>
              <select
                className="mr-select"
                value={stage.sandbox ?? ""}
                onChange={(e) => update({ sandbox: e.target.value || undefined })}
              >
                <option value="">Workflow default ({draft.sandbox_default ?? "off"})</option>
                {SANDBOX.map(([value, label]) => (
                  <option key={value} value={value}>
                    {label}
                  </option>
                ))}
              </select>
            </label>
            <label className="mr-field is-wide">
              <span className="mr-field-label">
                Instructions
                <span className="mr-field-hint" style={{ fontWeight: 400 }}>
                  Added to the prompt for this stage
                </span>
              </span>
              <textarea
                className="mr-textarea"
                rows={5}
                value={stage.instructions ?? ""}
                onChange={(e) => update({ instructions: e.target.value })}
              />
            </label>
          </div>
        </section>
      )}

      {dirty && (
        <div className="mr-savebar">
          <span>Unsaved changes to {draft.name}</span>
          <button
            type="button"
            className="mr-btn is-ghost"
            onClick={() => {
              setDraft(current ? structuredClone(current) : null);
              setDirty(false);
            }}
          >
            Discard
          </button>
          <button
            type="button"
            className="mr-btn is-teal"
            disabled={Boolean(busy)}
            onClick={async () => {
              if (await saveWorkflow(draft)) setDirty(false);
            }}
          >
            <Save size={15} /> Save workflow
          </button>
        </div>
      )}
    </div>
  );
}
