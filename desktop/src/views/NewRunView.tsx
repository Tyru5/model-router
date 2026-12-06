import { ArrowRight, Eye, FolderOpen, Play, ShieldAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { transport } from "../api/transport";
import type { StatsDto } from "../api/types";
import { AttachmentBar, filesToUploads, MAX_ATTACHMENTS } from "../components/Attachments";
import { ForecastLanes } from "../components/Lanes";
import { stageMedianMs } from "../lanes";
import { useAppStore } from "../store/useAppStore";

export function NewRunView() {
  const {
    activeProject,
    selectedWorkflowName,
    setSelectedWorkflow,
    taskDraft,
    setTaskDraft,
    taskAttachments,
    setTaskAttachments,
    worktreeMode,
    setWorktreeMode,
    requestPreview,
    startRun,
    openProject,
    openTrustModal,
    setView,
    busy,
    notify,
  } = useAppStore();
  const projectPath = activeProject?.project.path;
  const [history, setHistory] = useState<StatsDto | null>(null);
  const taskBox = useRef<HTMLDivElement>(null);

  // This project's past runs size each stage's forecast clip.
  useEffect(() => {
    setHistory(null);
    if (!projectPath) return;
    let gone = false;
    transport
      .getStats(projectPath, false)
      .then((s) => !gone && setHistory(s))
      .catch(() => {});
    return () => {
      gone = true;
    };
  }, [projectPath]);

  if (!activeProject) {
    return (
      <div className="mr-empty">
        <h2>Open a project to start</h2>
        <p>Pick the repository you want the agents to work in.</p>
        <button
          type="button"
          className="mr-btn is-teal"
          onClick={async () => {
            const path = await transport.pickFolder();
            if (path) await openProject(path);
          }}
        >
          <FolderOpen size={15} /> Open folder…
        </button>
      </div>
    );
  }

  const { project, settings } = activeProject;
  const workflows = settings.workflows;
  const workflow = workflows.find((w) => w.name === selectedWorkflowName) ?? workflows[0];
  const canStart = Boolean(taskDraft.trim()) && Boolean(workflow) && !busy;

  return (
    <div className="mr-form is-fill">
      <header className="mr-head">
        <h1>Start a run</h1>
      </header>

      {!project.trusted && project.trust_review && (
        <div className="mr-callout">
          <ShieldAlert size={16} />
          <p>
            This repo's <code>.model-router.toml</code> has sections that run commands or loosen permissions. They're
            ignored until you review them.
          </p>
          <button type="button" className="mr-btn is-ghost is-small" onClick={openTrustModal}>
            Review
          </button>
        </div>
      )}

      <div className="mr-field is-grow" ref={taskBox}>
        <label className="mr-field-label" htmlFor="mr-task">
          What should the agents do?
        </label>
        <textarea
          id="mr-task"
          className="mr-textarea mr-task"
          rows={4}
          value={taskDraft}
          onChange={(e) => setTaskDraft(e.target.value)}
          onPaste={(e) => {
            // Pasted files (a screenshot, a copied file) become uploads; text pastes as usual.
            const files = Array.from(e.clipboardData.files);
            if (!files.length) return;
            e.preventDefault();
            if (taskAttachments.length + files.length > MAX_ATTACHMENTS) {
              notify("error", `Attach at most ${MAX_ATTACHMENTS} files or repositories.`);
              return;
            }
            void filesToUploads(files, notify).then((more) =>
              setTaskAttachments([...useAppStore.getState().taskAttachments, ...more]),
            );
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && canStart) {
              e.preventDefault();
              void startRun();
            }
          }}
          placeholder="Describe the change. For example: keep unit tests out of the user's config directory, and use MODEL_ROUTER_CONFIG_DIR as the override."
          autoFocus
        />
        <AttachmentBar
          items={taskAttachments}
          onChange={setTaskAttachments}
          uploads
          project={project.path}
          dropRef={taskBox}
          notify={notify}
        />
      </div>

      <div className="mr-field">
        <span className="mr-field-label">Workflow</span>
        {workflows.length === 0 ? (
          <p className="mr-field-hint">
            This project has no workflows yet.{" "}
            <button type="button" className="mr-link" onClick={() => setView("workflows")}>
              Set one up
            </button>
          </p>
        ) : (
          <div className="mr-cards" role="radiogroup" aria-label="Workflow">
            {workflows.map((w) => {
              const on = w.stages.filter((s) => s.enabled !== false);
              return (
                <button
                  type="button"
                  role="radio"
                  key={w.name}
                  aria-checked={w.name === workflow?.name}
                  className="mr-card-choice"
                  onClick={() => setSelectedWorkflow(w.name)}
                >
                  <b>{w.name}</b>
                  <small>
                    {on.length} {on.length === 1 ? "stage" : "stages"}: {on.map((s) => s.name).join(", ")}
                  </small>
                </button>
              );
            })}
          </div>
        )}
      </div>

      {workflow && (
        <div className="mr-field">
          <span className="mr-field-label">
            How it should go
            <button type="button" className="mr-link" style={{ fontWeight: 500 }} onClick={() => setView("workflows")}>
              Change models <ArrowRight size={13} />
            </button>
          </span>
          <ForecastLanes
            stages={workflow.stages}
            forecast={workflow.stages.map((st) => {
              const row = stageMedianMs(history?.rows, st);
              return { medianMs: row?.median_ms ?? null, runs: row?.runs ?? 0, successRate: row?.success_rate ?? null };
            })}
          />
        </div>
      )}

      <footer className="mr-form-foot">
        <label className="mr-option">
          <input type="checkbox" checked={worktreeMode} onChange={(e) => setWorktreeMode(e.target.checked)} />
          <span>
            <b>Work in a separate worktree</b>
            <small>Your checkout stays as it is until you apply the changes.</small>
          </span>
        </label>
        <button
          type="button"
          className="mr-btn is-ghost"
          onClick={() => void requestPreview()}
          disabled={!workflow}
          title="The exact command each stage will run. No model calls."
        >
          <Eye size={15} /> Preview commands
        </button>
        <button type="button" className="mr-btn is-teal" onClick={() => void startRun()} disabled={!canStart}>
          <Play size={15} /> Start run <kbd>Ctrl ↵</kbd>
        </button>
      </footer>
    </div>
  );
}
