import { useEffect, useRef, useState, type ReactNode } from "react";
import { Save, Split } from "lucide-react";
import type { StageConfig, WorkflowConfig } from "../api/types";
import { AgentPicker } from "../components/AgentPicker";
import { AttachmentBar } from "../components/Attachments";
import { Picker, type PickerOption } from "../components/Picker";
import { StageChannel } from "../components/StageChannel";
import { stageCell } from "../runStatus";
import { useAppStore } from "../store/useAppStore";

const SANDBOX: PickerOption[] = [
  { value: "by-role", label: "By role", description: "Read-only for research, planning, review, and summary" },
  { value: "off", label: "Off", description: "The harness's own permissions apply" },
  { value: "read-only", label: "Read-only", description: "No file writes" },
  { value: "workspace-write", label: "Workspace write", description: "Writes only inside the project" },
].map((o) => ({ ...o, sub: o.value }));

const MODES: PickerOption[] = [
  { value: "unattended", label: "On its own", description: "Runs unattended and hands off when done" },
  { value: "interactive", label: "With you, in a terminal", description: "Opens an interactive terminal you work in" },
].map((o) => ({ ...o, sub: o.value }));

/** Label and description on the left, the control on the right. */
function SettingRow({ label, description, children }: { label: string; description: string; children: ReactNode }) {
  return (
    <div className="mr-row">
      <div className="mr-row-text">
        <span className="mr-row-label">{label}</span>
        <span className="mr-row-desc">{description}</span>
      </div>
      <div className="mr-row-control">{children}</div>
    </div>
  );
}

export function WorkflowsView() {
  const { activeProject, selectedWorkflowName, setSelectedWorkflow, saveWorkflow, busy, notify } = useAppStore();
  const workflows = activeProject?.settings.workflows ?? [];
  const current = workflows.find((w) => w.name === selectedWorkflowName) ?? workflows[0] ?? null;

  const [draft, setDraft] = useState<WorkflowConfig | null>(current ? structuredClone(current) : null);
  const [selected, setSelected] = useState(0);
  const [dirty, setDirty] = useState(false);
  const instructionsBox = useRef<HTMLDivElement>(null);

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

  return (
    <div className="mr-form is-fill">
      <header className="mr-head">
        <h1>Workflows</h1>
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
        <section className="mr-boxed mr-stage-edit" aria-label={`${stage.name} settings`}>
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
          <div className="mr-stage-body">
            <div className="mr-rows">
              <SettingRow label="Harness and model" description="Which agent runs this stage, and which of its models.">
                <AgentPicker stage={stage} onChange={update} />
              </SettingRow>
              <SettingRow label="How it runs" description="Whether the stage runs alone or in a terminal with you.">
                <Picker label="How it runs" value={stage.mode ?? "unattended"} options={MODES} onChange={(mode) => update({ mode })} />
              </SettingRow>
              <SettingRow label="Sandbox" description="What the harness may write while this stage runs.">
                <Picker
                  label="Sandbox"
                  value={stage.sandbox ?? ""}
                  options={[
                    {
                      value: "",
                      label: `Workflow default (${draft.sandbox_default ?? "off"})`,
                      description: "Uses the workflow's sandbox setting",
                    },
                    ...SANDBOX,
                  ]}
                  onChange={(sandbox) => update({ sandbox: sandbox || undefined })}
                />
              </SettingRow>
              {stage.fan_out && (
                <div className="mr-row is-note">
                  <Split size={15} aria-hidden />
                  <p>
                    {stage.fan_out.candidates.length} candidates run this stage and the best result continues. Edit them in{" "}
                    <code>.model-router.toml</code>.
                  </p>
                </div>
              )}
            </div>
            <div className="mr-row is-wide mr-stage-instructions" ref={instructionsBox}>
              <label className="mr-row-text" htmlFor="mr-stage-instructions">
                <span className="mr-row-label">Instructions</span>
                <span className="mr-row-desc">
                  Added to the prompt for this stage. Attached files and repositories are copied into each run when it
                  starts; ones outside the project need the project trusted.
                </span>
              </label>
              <textarea
                id="mr-stage-instructions"
                className="mr-textarea"
                rows={5}
                value={stage.instructions ?? ""}
                onChange={(e) => update({ instructions: e.target.value })}
              />
              <AttachmentBar
                items={stage.attachments ?? []}
                onChange={(attachments) => update({ attachments })}
                uploads={false}
                project={activeProject.project.path}
                dropRef={instructionsBox}
                notify={notify}
              />
            </div>
          </div>
        </section>
      )}

      {dirty && (
        <div className="mr-savebar">
          <span>Unsaved changes to {draft.name}. Runs you start after saving use them.</span>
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
