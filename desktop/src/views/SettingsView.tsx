import type { ReactNode } from "react";
import {
  ArrowUpRight,
  FolderGit2,
  Info,
  Keyboard,
  LoaderCircle,
  RefreshCw,
  Settings2,
  SquareTerminal,
  X,
  type LucideIcon,
} from "lucide-react";
import { transport } from "../api/transport";
import type { UpdateStatus } from "../api/types";
import creatorPortrait from "../assets/about-creator.webp";
import { useDialogLayer } from "../components/Dialog";
import { Mark } from "../components/Mark";
import { SIDEBAR_WIDTH, useAppStore, type SettingsSection } from "../store/useAppStore";

const MAC = navigator.platform.startsWith("Mac");
const REPO = "https://github.com/Tyru5/model-router";

const SECTIONS: { id: SettingsSection; label: string; icon: LucideIcon }[] = [
  { id: "general", label: "General", icon: Settings2 },
  { id: "project", label: "Project", icon: FolderGit2 },
  { id: "environment", label: "Shell environment", icon: SquareTerminal },
  { id: "shortcuts", label: "Keyboard shortcuts", icon: Keyboard },
  { id: "about", label: "About", icon: Info },
];

/** Opens with ⌘, (Ctrl+, elsewhere), the app menu's Settings…, or the sidebar. */
export function SettingsView({ section }: { section: SettingsSection }) {
  const { openSettings, closeSettings } = useAppStore();
  useDialogLayer(closeSettings);
  const current = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0];

  return (
    <div className="mr-scrim mr-settings-scrim" onMouseDown={(e) => e.target === e.currentTarget && closeSettings()}>
      <div className="mr-settings" role="dialog" aria-modal="true" aria-label="Settings">
        <nav className="mr-settings-nav" aria-label="Settings sections">
          <h2>Settings</h2>
          {SECTIONS.map(({ id, label, icon: Icon }) => (
            <button
              type="button"
              key={id}
              aria-current={id === current.id ? "page" : undefined}
              onClick={() => openSettings(id)}
            >
              <Icon size={16} /> {label}
            </button>
          ))}
        </nav>
        <div className="mr-settings-main">
          <header>
            <h1>{current.label}</h1>
            <button type="button" className="mr-icon-btn" onClick={closeSettings} aria-label="Close" title="Close (Esc)">
              <X size={16} />
            </button>
          </header>
          <div className="mr-settings-scroll">
            <div className="mr-settings-page">
              {current.id === "general" && <GeneralPage />}
              {current.id === "project" && <ProjectPage />}
              {current.id === "environment" && <EnvironmentPage />}
              {current.id === "shortcuts" && <ShortcutsPage />}
              {current.id === "about" && <AboutPage />}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

function Section({ title, description, children }: { title: string; description?: string; children: ReactNode }) {
  return (
    <section className="mr-set-section">
      <div className="mr-set-section-head">
        <h2>{title}</h2>
        {description && <p>{description}</p>}
      </div>
      <div className="mr-set-group">{children}</div>
    </section>
  );
}

function Row({
  title,
  description,
  control,
  children,
}: {
  title: ReactNode;
  description?: ReactNode;
  control?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="mr-set-row">
      <div className="mr-set-row-main">
        <div className="mr-set-row-text">
          <h3>{title}</h3>
          {description && <p>{description}</p>}
        </div>
        {control && <div className="mr-set-row-control">{control}</div>}
      </div>
      {children}
    </div>
  );
}

function Switch({ on, label, onChange }: { on: boolean; label: string; onChange: (on: boolean) => void }) {
  return (
    <button type="button" role="switch" aria-checked={on} aria-label={label} className="mr-switch" onClick={() => onChange(!on)} />
  );
}

function Kbd({ keys }: { keys: string }) {
  return <kbd className="mr-kbd">{keys}</kbd>;
}

const key = (mac: string, other: string) => (MAC ? mac : other);

function GeneralPage() {
  const { sidebarOpen, sidebarWidth, toggleSidebar, setSidebarWidth, update } = useAppStore();
  return (
    <>
      <Section title="Sidebar">
        <Row
          title="Show sidebar"
          description={
            <>
              Hide it to give a run the whole window. <Kbd keys={key("⌘B", "Ctrl+B")} /> toggles it anywhere.
            </>
          }
          control={<Switch on={sidebarOpen} label="Show sidebar" onChange={toggleSidebar} />}
        />
        <Row
          title="Width"
          description="Drag the sidebar's right edge to resize it. Double-click the edge to reset."
          control={
            <>
              <span className="mr-set-value">{sidebarWidth} px</span>
              <button
                type="button"
                className="mr-btn is-ghost is-small"
                disabled={sidebarWidth === SIDEBAR_WIDTH.default}
                onClick={() => setSidebarWidth(SIDEBAR_WIDTH.default)}
              >
                Reset
              </button>
            </>
          }
        />
      </Section>
      <UpdatesSection update={update} />
    </>
  );
}

function updateCopy(u: UpdateStatus | null): { text: string; tint?: string } {
  if (!u) return { text: "Checking whether this build can update itself…" };
  switch (u.phase) {
    case "unsupported":
      return { text: u.reason };
    case "idle":
      return { text: "Checks at launch and every 4 hours. Updates download in the background." };
    case "checking":
      return { text: "Checking for updates…" };
    case "up_to_date":
      return { text: "You're on the latest version.", tint: "ok" };
    case "downloading":
      return { text: `Downloading ${u.version}${u.percent == null ? "…" : ` · ${u.percent}%`}` };
    case "ready":
      return { text: `Version ${u.version} is installed. Restart to start using it.`, tint: "ok" };
    case "error":
      return { text: u.message, tint: "red" };
  }
}

function UpdatesSection({ update }: { update: UpdateStatus | null }) {
  const { checkForUpdates, restartToUpdate } = useAppStore();
  const copy = updateCopy(update);
  const phase = update?.phase;
  const busy = phase === "checking" || phase === "downloading";
  return (
    <Section title="Updates">
      <Row
        title={
          <>
            Version <code className="mr-set-version">{update?.current_version ?? "…"}</code>
          </>
        }
        description={<span className={copy.tint ? `is-tint-${copy.tint === "ok" ? "teal" : copy.tint}` : undefined}>{copy.text}</span>}
        control={
          phase === "ready" ? (
            <button type="button" className="mr-btn is-teal is-small" onClick={() => void restartToUpdate()}>
              <RefreshCw size={14} /> Restart to update
            </button>
          ) : (
            <button
              type="button"
              className="mr-btn is-ghost is-small"
              disabled={!update || phase === "unsupported" || busy}
              onClick={() => void checkForUpdates()}
            >
              {busy && <LoaderCircle size={14} className="mr-spin" />}
              {phase === "checking" ? "Checking…" : phase === "downloading" ? "Downloading…" : "Check for updates"}
            </button>
          )
        }
      >
        {update?.phase === "downloading" && (
          <div className="mr-meter" role="progressbar" aria-label="Update download" aria-valuenow={update.percent ?? undefined}>
            <span style={{ width: `${update.percent ?? 8}%` }} className={update.percent == null ? "is-indeterminate" : ""} />
          </div>
        )}
      </Row>
      <Row
        title="Release notes"
        description="What changed in each version, on GitHub."
        control={
          <button type="button" className="mr-btn is-ghost is-small" onClick={() => transport.openExternal(`${REPO}/releases`)}>
            Open <ArrowUpRight size={14} />
          </button>
        }
      />
    </Section>
  );
}

const tildePath = (p: string) => p.replace(/^\/(?:Users|home)\/[^/]+(?=\/|$)/, "~");

function ProjectPage() {
  const { activeProject, openProject, openTrustModal, revokeTrust, closeSettings } = useAppStore();
  if (!activeProject) {
    return <p className="mr-set-empty">No project is open. Choose a folder from the sidebar's project switcher.</p>;
  }
  const { project } = activeProject;
  const repo = project.repo;
  // "Trusted" only when something needed trust; otherwise there is nothing to revoke.
  const trustedParts = project.trusted && project.needs_trust;
  const pick = async () => {
    const path = await transport.pickFolder();
    if (path) await openProject(path);
  };
  return (
    <>
      <Section title={project.name}>
        <Row
          title="Folder"
          description={<code title={project.path}>{tildePath(project.path)}</code>}
          control={
            <button type="button" className="mr-btn is-ghost is-small" onClick={() => void pick()}>
              Open another…
            </button>
          }
        />
        <Row
          title="Git"
          description={
            repo
              ? `${repo.detached ? "Detached HEAD" : `On ${repo.head}`}${repo.changes ? ` · ${repo.changes} changed files` : " · clean"}`
              : "Not a Git repository. Runs work in place; worktrees and Ship need Git."
          }
        />
        <Row
          title="Workflows come from"
          description={
            project.config_source ? <code>{tildePath(project.config_source)}</code> : "Your global settings (no .model-router.toml here)."
          }
        />
        <Row title="Saving a workflow writes" description={<code>{tildePath(project.save_path)}</code>} />
      </Section>
      <Section
        title="Trust"
        description="A project's .model-router.toml can run commands, loosen permissions, or set custom endpoints. Those parts apply only after you review and trust them."
      >
        <Row
          title={trustedParts ? "Trusted" : project.trust_review ? "Needs your review" : "Nothing to review"}
          description={
            trustedParts
              ? "Commands, permission changes, and endpoints in this project's config apply."
              : project.trust_review
                ? "Parts of this project's config are ignored until you review them."
                : "This project's config has nothing that needs trust."
          }
          control={
            trustedParts ? (
              <button type="button" className="mr-btn is-ghost is-small" onClick={() => void revokeTrust()}>
                Revoke trust
              </button>
            ) : project.trust_review ? (
              <button
                type="button"
                className="mr-btn is-warn is-small"
                onClick={() => {
                  closeSettings();
                  void openTrustModal();
                }}
              >
                Review…
              </button>
            ) : null
          }
        />
      </Section>
    </>
  );
}

function EnvironmentPage() {
  const { shellEnv, refreshShellEnv } = useAppStore();
  const state = shellEnv?.state;
  return (
    <Section
      title="Login shell"
      description="Harnesses run with your login shell's PATH and provider key names, read once at launch. Keys stay in memory and are never saved."
    >
      <Row
        title={shellEnv?.shell ? <code>{shellEnv.shell}</code> : "Shell"}
        description={
          !shellEnv || state === "initializing"
            ? "Reading your shell…"
            : state === "fallback"
              ? `Using the app's own PATH, not your shell's.${shellEnv.note ? ` ${shellEnv.note}` : ""}`
              : state === "cached"
                ? "Using the PATH saved from an earlier launch. Restart to pick up provider keys."
                : `Loaded ${shellEnv.path_entries.length} PATH entries${shellEnv.updated_at ? `, ${new Date(shellEnv.updated_at).toLocaleString()}` : ""}.`
        }
        control={
          <button type="button" className="mr-btn is-ghost is-small" onClick={() => void refreshShellEnv()}>
            <RefreshCw size={14} /> Check again
          </button>
        }
      >
        {shellEnv && shellEnv.path_entries.length > 0 && (
          <ol className="mr-set-paths">
            {shellEnv.path_entries.map((p, i) => (
              <li key={`${i}:${p}`}>{tildePath(p)}</li>
            ))}
          </ol>
        )}
      </Row>
      <Row title="Changes apply after a restart" description="Checking again updates the saved PATH for the next launch." />
    </Section>
  );
}

const SHORTCUTS: [string, string, string][] = [
  ["New run", "⌘N", "Ctrl+N"],
  ["Start the run you're writing", "⌘↩", "Ctrl+Enter"],
  ["Attach files to the task or stage you're editing", "⌘U", "Ctrl+U"],
  ["Show or hide the sidebar", "⌘B", "Ctrl+B"],
  ["Settings", "⌘,", "Ctrl+,"],
  ["Close a dialog or card", "Esc", "Esc"],
  ["Open a link in the terminal", "⌘-click", "Ctrl+click"],
  // Only the macOS app menu has Quit; elsewhere the window's close button asks.
  ["Quit, asking first if runs are live", "⌘Q", ""],
];

function ShortcutsPage() {
  return (
    <Section
      title="Shortcuts"
      description={
        MAC
          ? "These work from anywhere in the app, a terminal included. Control keys in a terminal go to the harness."
          : "These work from anywhere in the app, except inside a terminal, which keeps its own keys."
      }
    >
      {SHORTCUTS.filter(([, mac, other]) => (MAC ? mac : other)).map(([label, mac, other]) => (
        <Row key={label} title={label} control={<Kbd keys={MAC ? mac : other} />} />
      ))}
    </Section>
  );
}

function AboutPage() {
  const { update } = useAppStore();
  const link = (label: string, url: string) => (
    <button type="button" className="mr-btn is-ghost is-small" onClick={() => transport.openExternal(url)}>
      {label} <ArrowUpRight size={14} />
    </button>
  );
  return (
    <>
      <div className="mr-about">
        <Mark size={72} />
        <div>
          <h2>Model Router</h2>
          <p>
            Version <code>{update?.current_version ?? "…"}</code>
          </p>
          <p className="mr-faint">One coding task, run through several agents.</p>
        </div>
      </div>
      <Section title="About the creator">
        <div className="mr-about-creator">
          <div className="mr-set-row-text">
            <h3>Tyrus Malmström</h3>
            <p>I’m a full-stack developer and the creator of Model Router.</p>
            {link("GitHub profile", "https://github.com/Tyru5")}
          </div>
          <div className="mr-about-portrait">
            <img src={creatorPortrait} alt="Portrait of Tyrus Malmström" />
          </div>
        </div>
      </Section>
      <Section title="Links">
        <Row title="Documentation" description="How the desktop app, workflows, and harnesses work." control={link("Open", "https://model-router.dev/docs/desktop")} />
        <Row title="Source code" description="MIT licensed, on GitHub." control={link("Open", REPO)} />
        <Row
          title="Terminal app"
          description={
            <>
              Runs started here also show in <code>mr</code>, and interactive stages can move between the two.
            </>
          }
        />
      </Section>
    </>
  );
}
