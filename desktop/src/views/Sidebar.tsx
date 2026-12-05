import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import {
  ChevronDown,
  Cpu,
  FolderOpen,
  PanelLeftClose,
  Plus,
  RefreshCw,
  Settings,
  ShieldAlert,
  Waypoints,
} from "lucide-react";
import { transport } from "../api/transport";
import { Mark } from "../components/Mark";
import { prefetchRun, RunHoverCard } from "../components/RunHoverCard";
import type { RunListItem } from "../api/types";
import { relativeTime, runGroup, runRowStatus, type RunGroup } from "../runStatus";
import { SIDEBAR_WIDTH, useAppStore } from "../store/useAppStore";

const MAC = navigator.platform.startsWith("Mac");

/**
 * The sidebar's right edge: drag to resize, double-click to reset. The width
 * follows the pointer through a CSS variable and is saved on release;
 * dragging well past the minimum hides the sidebar.
 */
function ResizeHandle() {
  const { sidebarWidth, setSidebarWidth, toggleSidebar } = useAppStore();
  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const handle = e.currentTarget;
    const root = handle.closest<HTMLElement>(".mr");
    if (!root) return;
    handle.setPointerCapture(e.pointerId);
    const startX = e.clientX;
    let width = sidebarWidth;
    root.classList.add("is-resizing");
    const move = (ev: PointerEvent) => {
      width = sidebarWidth + ev.clientX - startX;
      const shown = Math.min(SIDEBAR_WIDTH.max, Math.max(SIDEBAR_WIDTH.min, width));
      root.style.setProperty("--side-w", `${shown}px`);
    };
    const up = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      root.classList.remove("is-resizing");
      if (width < SIDEBAR_WIDTH.min * 0.6) {
        root.style.setProperty("--side-w", `${sidebarWidth}px`);
        toggleSidebar();
      } else {
        setSidebarWidth(width);
      }
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  };
  const onKeyDown = (e: ReactKeyboardEvent) => {
    const step = e.shiftKey ? 48 : 16;
    if (e.key === "ArrowLeft") setSidebarWidth(sidebarWidth - step);
    else if (e.key === "ArrowRight") setSidebarWidth(sidebarWidth + step);
    else return;
    e.preventDefault();
  };
  return (
    <div
      className="mr-side-resize"
      role="separator"
      aria-orientation="vertical"
      aria-label="Resize sidebar"
      aria-valuemin={SIDEBAR_WIDTH.min}
      aria-valuemax={SIDEBAR_WIDTH.max}
      aria-valuenow={sidebarWidth}
      tabIndex={0}
      title="Drag to resize · double-click to reset"
      onPointerDown={onPointerDown}
      onDoubleClick={() => setSidebarWidth(SIDEBAR_WIDTH.default)}
      onKeyDown={onKeyDown}
    />
  );
}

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
              <small title={p.path}>{p.path.replace(/^\/(?:Users|home)\/[^/]+(?=\/|$)/, "~")}</small>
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
    openSettings,
    toggleSidebar,
    sidebarOpen,
  } = useAppStore();

  // ⌘N on macOS, Ctrl+N elsewhere, starts a new run from anywhere. Ctrl+N on
  // macOS stays a text-editing key (next line).
  useEffect(() => {
    const mac = navigator.platform.startsWith("Mac");
    const onKey = (e: KeyboardEvent) => {
      const primary = mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      if (primary && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "n" && activeProject) {
        e.preventDefault();
        setView("new");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [activeProject, setView]);

  // Hover intent: a card opens after a short rest on a row, then follows the
  // pointer from row to row at once, and closes shortly after it leaves.
  const [card, setCard] = useState<{ id: string; top: number; open: boolean } | null>(null);
  const openTimer = useRef<number>(0);
  const closeTimer = useRef<number>(0);
  const asideRef = useRef<HTMLElement>(null);
  const showCard = (item: RunListItem, row: HTMLElement) => {
    window.clearTimeout(closeTimer.current);
    window.clearTimeout(openTimer.current);
    const top = row.getBoundingClientRect().top;
    const project = activeProject?.project.path;
    if (project) void prefetchRun(project, item);
    if (card?.open) setCard({ id: item.summary.id, top, open: true });
    else openTimer.current = window.setTimeout(() => setCard({ id: item.summary.id, top, open: true }), 420);
  };
  const hideCard = (now = false) => {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    // Fade out, then unmount so a closed card stops fetching its run.
    const close = () => {
      setCard((c) => (c ? { ...c, open: false } : c));
      closeTimer.current = window.setTimeout(() => setCard((c) => (c && !c.open ? null : c)), 200);
    };
    if (now) close();
    else closeTimer.current = window.setTimeout(close, 160);
  };
  useEffect(() => {
    if (!card?.open) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && hideCard(true);
    const onScroll = () => hideCard(true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("resize", onScroll);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", onScroll);
    };
  }, [card?.open]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(
    () => () => {
      window.clearTimeout(openTimer.current);
      window.clearTimeout(closeTimer.current);
    },
    [],
  );
  const cardItem = card ? runs.find((r) => r.summary.id === card.id) : undefined;

  const needsTrust = activeProject && !activeProject.project.trusted && activeProject.project.trust_review;

  return (
    <aside className="mr-side" ref={asideRef} aria-hidden={!sidebarOpen} inert={!sidebarOpen}>
      <div className="mr-titlebar-drag" data-tauri-drag-region />
      <div className="mr-brand" data-tauri-drag-region="deep">
        <Mark size={24} />
        <span>Model Router</span>
        <button
          type="button"
          className="mr-icon-btn mr-side-toggle"
          onClick={toggleSidebar}
          aria-label="Hide sidebar"
          title={`Hide sidebar (${MAC ? "⌘B" : "Ctrl+B"})`}
        >
          <PanelLeftClose size={16} />
        </button>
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
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
          <Plus size={15} /> New run
        </span>
        <kbd>{MAC ? "⌘N" : "Ctrl N"}</kbd>
      </button>

      <div className="mr-runs" onScroll={() => hideCard(true)}>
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
                    onClick={() => {
                      hideCard(true);
                      void selectRun(item.summary.id);
                    }}
                    onPointerEnter={(e) => showCard(item, e.currentTarget)}
                    onPointerLeave={() => hideCard()}
                    onFocus={(e) => showCard(item, e.currentTarget)}
                    onBlur={() => hideCard()}
                    aria-describedby={card?.open && card.id === item.summary.id ? "mr-run-hovercard" : undefined}
                  >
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
        <button type="button" onClick={() => openSettings()}>
          <Settings size={16} /> Settings
          <kbd className="mr-side-kbd">{MAC ? "⌘," : "Ctrl ,"}</kbd>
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
      <ResizeHandle />
      {card && cardItem && activeProject && (
        <RunHoverCard
          project={activeProject.project.path}
          item={cardItem}
          anchorTop={card.top}
          left={(asideRef.current?.getBoundingClientRect().right ?? 264) + 8}
          open={card.open}
        />
      )}
    </aside>
  );
}
