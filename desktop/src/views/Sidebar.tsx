import { useEffect, useRef, useState } from "react";
import { ChevronDown, Cpu, FolderOpen, Plus, RefreshCw, ShieldAlert, Waypoints } from "lucide-react";
import { transport } from "../api/transport";
import { Mark } from "../components/Mark";
import { relativeTime, runGroup, runRowStatus, type RunGroup } from "../runStatus";
import { useAppStore } from "../store/useAppStore";

const GROUPS: [RunGroup, string][] = [
  ["needs", "Needs you"],
  ["running", "Running"],
  ["finished", "Finished"],
];

function ProjectSwitcher() {
  const { recentProjects, activeProject, openProject } = useAppStore();
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (!wrapRef.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [open]);

  const pick = async () => {
    setOpen(false);
    const path = await transport.pickFolder();
    if (path) await openProject(path);
  };

  const project = activeProject?.project;
  const repo = project?.repo;

  return (
    <div className="mr-project-wrap" ref={wrapRef}>
      <button
        type="button"
        className="mr-project"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => (recentProjects.length > 0 || project ? setOpen((v) => !v) : void pick())}
      >
        <span>
          <b>{project?.name ?? "Open a project"}</b>
          <small>
            {repo
              ? `${repo.detached ? "detached" : repo.head}${repo.changes ? ` · ${repo.changes} changed` : ""}`
              : project
                ? "Not a Git repository"
                : "Choose a folder to start"}
          </small>
        </span>
        <ChevronDown size={15} />
      </button>
      {open && (
        <div className="mr-menu" role="menu">
          {recentProjects.map((p) => (
            <button
              type="button"
              role="menuitem"
              key={p.path}
              onClick={() => {
                setOpen(false);
                if (p.path !== project?.path) void openProject(p.path);
              }}
            >
              <span>{p.name}</span>
              <small>{p.path}</small>
            </button>
          ))}
          {recentProjects.length > 0 && <hr />}
          <button type="button" role="menuitem" onClick={() => void pick()}>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
              <FolderOpen size={14} /> Open another folder…
            </span>
          </button>
        </div>
      )}
    </div>
  );
}

export function Sidebar() {
  const {
    view,
    setView,
    activeProject,
    runs,
    activeRunId,
    shellEnv,
    selectRun,
    openTrustModal,
    refreshShellEnv,
  } = useAppStore();

  const needsTrust = activeProject && !activeProject.project.trusted && activeProject.project.trust_review;

  return (
    <aside className="mr-side">
      <div className="mr-titlebar-drag" data-tauri-drag-region />
      <div className="mr-brand" data-tauri-drag-region="deep">
        <Mark size={24} />
        <span>Model Router</span>
      </div>

      <ProjectSwitcher />

      {needsTrust && (
        <button type="button" className="mr-trust-note" onClick={openTrustModal}>
          <ShieldAlert size={15} /> Project config needs your review
        </button>
      )}

      <button
        type="button"
        className={`mr-new-btn ${view === "new" ? "is-on" : ""}`}
        onClick={() => setView("new")}
        disabled={!activeProject}
      >
        <Plus size={16} /> New run
      </button>

      <div className="mr-runs">
        {activeProject && runs.length === 0 && <p className="mr-runs-empty">Runs you start appear here.</p>}
        {GROUPS.map(([key, label]) => {
          const items = runs.filter((r) => runGroup(r) === key);
          if (!items.length) return null;
          return (
            <section key={key}>
              <h2>
                {label}
                {key === "needs" && <span className="mr-count">{items.length}</span>}
              </h2>
              {items.map((item) => {
                const { text, tint } = runRowStatus(item);
                const selected = view === "runs" && activeRunId === item.summary.id;
                return (
                  <button
                    type="button"
                    key={item.summary.id}
                    className={`mr-run ${selected ? "is-selected" : ""}`}
                    onClick={() => void selectRun(item.summary.id)}
                    title={item.summary.task}
                  >
                    <i className={`mr-dot is-${tint}`} />
                    <span className="mr-run-task">{item.summary.task}</span>
                    <span className={`mr-run-status is-tint-${tint}`}>{text}</span>
                    <span className="mr-run-when">{relativeTime(item.summary.updated_at)}</span>
                  </button>
                );
              })}
            </section>
          );
        })}
      </div>

      <nav className="mr-side-nav" aria-label="Setup">
        <button type="button" className={view === "workflows" ? "is-on" : ""} onClick={() => setView("workflows")}>
          <Waypoints size={16} /> Workflows
        </button>
        <button type="button" className={view === "harnesses" ? "is-on" : ""} onClick={() => setView("harnesses")}>
          <Cpu size={16} /> Harnesses
        </button>
        <button
          type="button"
          onClick={() => void refreshShellEnv()}
          title={`${shellEnv?.note ? `${shellEnv.note}\n` : ""}Check your login shell again; changes apply after a restart`}
        >
          <RefreshCw size={16} />
          <span className="mr-env">
            {!shellEnv || shellEnv.state === "initializing"
              ? "Loading shell PATH…"
              : shellEnv.state === "fallback"
                ? "Using the app's PATH, not your shell's"
                : shellEnv.state === "cached"
                  ? `Saved shell PATH · restart for keys`
                  : `Shell PATH loaded · ${shellEnv.path_entries.length} entries`}
          </span>
        </button>
      </nav>
    </aside>
  );
}
