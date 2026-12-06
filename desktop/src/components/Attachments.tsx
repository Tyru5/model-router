import { FileText, GitBranch, Paperclip, Upload, X } from "lucide-react";
import { useEffect, useRef, useState, type RefObject } from "react";
import { isTauriRuntime, transport } from "../api/transport";
import type { Attachment } from "../api/types";

const MAC = navigator.platform.startsWith("Mac");
/** Opens Files… on the attach bar on screen: ⌘U on macOS, Ctrl+U elsewhere. */
export const ATTACH_KEY = MAC ? "⌘U" : "Ctrl+U";

/** `attachments::MAX_ATTACHMENTS` and `MAX_FILE_BYTES`; the run checks them again. */
export const MAX_ATTACHMENTS = 16;
const MAX_FILE_BYTES = 10 * 1024 * 1024;

type Notify = (kind: "info" | "error" | "success", text: string) => void;

function baseName(path: string) {
  return path.replace(/\/+$/, "").split("/").pop() || path;
}

/** A file inside the project is saved relative to it, so it needs no trust and moves with the repo. */
export function fileAttachment(path: string, project: string): Attachment {
  const root = project.replace(/\/+$/, "") + "/";
  return { kind: "file", path: path.startsWith(root) ? path.slice(root.length) : path };
}

/** Reads dropped or pasted files as uploads, refusing any larger than the run accepts. */
export async function filesToUploads(files: File[], notify: Notify): Promise<Attachment[]> {
  const out: Attachment[] = [];
  for (const file of files) {
    if (file.size > MAX_FILE_BYTES) {
      notify("error", `${file.name || "The file"} is larger than 10 MiB.`);
      continue;
    }
    const data = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result).replace(/^data:[^,]*,/, ""));
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });
    out.push({ kind: "upload", name: file.name || `pasted-${Date.now()}.${file.type.split("/")[1] || "bin"}`, data });
  }
  return out;
}

function describe(a: Attachment): { icon: typeof FileText; label: string; title: string } {
  switch (a.kind) {
    case "file":
      return { icon: FileText, label: baseName(a.path), title: a.path };
    case "upload":
      return { icon: Upload, label: a.name, title: `${a.name} (uploaded, ${Math.round((a.data.length * 3) / 4 / 1024)} KiB)` };
    case "repo": {
      const name = baseName(a.url).replace(/\.git$/, "");
      const label = `${name}${a.rev ? `@${a.rev}` : ""}${a.path ? `/${a.path}` : ""}`;
      return { icon: GitBranch, label, title: [a.url, a.rev && `at ${a.rev}`, a.path && `folder ${a.path}`].filter(Boolean).join(", ") };
    }
  }
}

/**
 * The attachments under an instructions box: chips, "Files…", "Git repository…", and file drops
 * on `dropRef`. `uploads` lets dropped or picked files without a path (the browser) become
 * uploads; a saved stage takes paths only.
 */
export function AttachmentBar({
  items,
  onChange,
  uploads,
  project,
  dropRef,
  notify,
}: {
  items: Attachment[];
  onChange: (items: Attachment[]) => void;
  uploads: boolean;
  project: string;
  dropRef: RefObject<HTMLElement | null>;
  notify: Notify;
}) {
  const [repoOpen, setRepoOpen] = useState(false);
  const [repo, setRepo] = useState({ url: "", rev: "", path: "" });
  const fileInput = useRef<HTMLInputElement>(null);
  // Drop handlers outlive renders; they read the latest list here.
  const latest = useRef({ items, onChange, project });
  latest.current = { items, onChange, project };

  const add = (more: Attachment[]) => {
    const { items, onChange } = latest.current;
    if (!more.length) return;
    if (items.length + more.length > MAX_ATTACHMENTS) {
      notify("error", `Attach at most ${MAX_ATTACHMENTS} files or repositories.`);
      return;
    }
    onChange([...items, ...more]);
  };

  // Files dropped on the instructions box. Tauri reports paths; a browser reports bytes.
  useEffect(() => {
    const el = dropRef.current;
    if (!el) return;
    const mark = (on: boolean) => {
      if (on) el.dataset.dropping = "true";
      else delete el.dataset.dropping;
    };
    if (isTauriRuntime()) {
      let unlisten: (() => void) | null = null;
      let gone = false;
      const inside = (p: { x: number; y: number }) => {
        const r = el.getBoundingClientRect();
        const x = p.x / window.devicePixelRatio;
        const y = p.y / window.devicePixelRatio;
        return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
      };
      void import("@tauri-apps/api/webview").then(({ getCurrentWebview }) =>
        getCurrentWebview()
          .onDragDropEvent(({ payload }) => {
            if (payload.type === "leave") return mark(false);
            const over = inside(payload.position);
            mark(payload.type !== "drop" && over);
            if (payload.type === "drop" && over) {
              add(payload.paths.map((p) => fileAttachment(p, latest.current.project)));
            }
          })
          .then((fn) => (gone ? fn() : (unlisten = fn))),
      );
      return () => {
        gone = true;
        unlisten?.();
        mark(false);
      };
    }
    const over = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes("Files")) return;
      e.preventDefault();
      mark(true);
    };
    const leave = (e: DragEvent) => {
      if (!el.contains(e.relatedTarget as Node | null)) mark(false);
    };
    const drop = (e: DragEvent) => {
      if (!e.dataTransfer?.files.length) return;
      e.preventDefault();
      mark(false);
      if (!uploads) {
        notify("info", "A browser does not share a dropped file's path. Use Files… and enter the path.");
        return;
      }
      void filesToUploads(Array.from(e.dataTransfer.files), notify).then(add);
    };
    el.addEventListener("dragover", over);
    el.addEventListener("dragleave", leave);
    el.addEventListener("drop", drop);
    return () => {
      el.removeEventListener("dragover", over);
      el.removeEventListener("dragleave", leave);
      el.removeEventListener("drop", drop);
      mark(false);
    };
  }, [dropRef, uploads]); // eslint-disable-line react-hooks/exhaustive-deps

  // ⌘U (Ctrl+U elsewhere) opens Files… while this bar is on screen, unless
  // a dialog (Settings, trust, a picker) or a terminal has the keyboard.
  const pickRef = useRef<() => Promise<void>>(async () => {});
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const primary = MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      if (!primary || e.shiftKey || e.altKey || e.key.toLowerCase() !== "u" || e.repeat) return;
      if ((e.target as HTMLElement | null)?.closest?.(".mr-term")) return;
      if (document.querySelector('[role="dialog"]')) return;
      e.preventDefault();
      void pickRef.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const pickFiles = async () => {
    const paths = await transport.pickFiles();
    if (paths) return add(paths.map((p) => fileAttachment(p, project)));
    // No native dialog (browser dev server): the task uploads, a stage needs a path.
    if (uploads) return fileInput.current?.click();
    const path = window.prompt("File path (absolute, or relative to the project):")?.trim();
    if (path) add([fileAttachment(path, project)]);
  };

  pickRef.current = pickFiles;

  const addRepo = () => {
    const url = repo.url.trim();
    if (!url) return;
    add([{ kind: "repo", url, ...(repo.rev.trim() && { rev: repo.rev.trim() }), ...(repo.path.trim() && { path: repo.path.trim() }) }]);
    setRepo({ url: "", rev: "", path: "" });
    setRepoOpen(false);
  };

  return (
    <div className="mr-attach">
      <div className="mr-attach-row">
        {items.map((a, i) => {
          const { icon: Icon, label, title } = describe(a);
          return (
            <span key={`${i}-${title}`} className="mr-attach-chip" title={title}>
              <Icon size={13} aria-hidden />
              <span className="mr-attach-name">{label}</span>
              <button
                type="button"
                aria-label={`Remove ${label}`}
                onClick={() => onChange(items.filter((_, j) => j !== i))}
              >
                <X size={12} />
              </button>
            </span>
          );
        })}
        <button
          type="button"
          className="mr-btn is-ghost is-small"
          onClick={() => void pickFiles()}
          title={`Attach files (${ATTACH_KEY})`}
        >
          <Paperclip size={13} /> Files… <kbd>{ATTACH_KEY}</kbd>
        </button>
        <button
          type="button"
          className="mr-btn is-ghost is-small"
          aria-expanded={repoOpen}
          onClick={() => setRepoOpen((o) => !o)}
        >
          <GitBranch size={13} /> Git repository…
        </button>
        {!items.length && (
          <span className="mr-attach-hint">{uploads ? "or drop or paste files here" : "or drop files here"}</span>
        )}
        <input
          ref={fileInput}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            const files = Array.from(e.target.files ?? []);
            e.target.value = "";
            void filesToUploads(files, notify).then(add);
          }}
        />
      </div>
      {repoOpen && (
        <form
          className="mr-attach-repo"
          onSubmit={(e) => {
            e.preventDefault();
            addRepo();
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.stopPropagation();
              setRepoOpen(false);
            }
          }}
        >
          <input
            className="mr-input is-mono"
            aria-label="Repository URL or local path"
            placeholder="https://github.com/org/repo.git, git@host:org/repo, or a local path"
            value={repo.url}
            onChange={(e) => setRepo({ ...repo, url: e.target.value })}
            autoFocus
          />
          <input
            className="mr-input is-mono"
            aria-label="Branch, tag, or commit"
            placeholder="Branch, tag, or commit"
            value={repo.rev}
            onChange={(e) => setRepo({ ...repo, rev: e.target.value })}
          />
          <input
            className="mr-input is-mono"
            aria-label="Folder in the repository"
            placeholder="Folder (optional)"
            value={repo.path}
            onChange={(e) => setRepo({ ...repo, path: e.target.value })}
          />
          <button type="submit" className="mr-btn is-teal is-small" disabled={!repo.url.trim()}>
            Attach
          </button>
          <button type="button" className="mr-btn is-ghost is-small" onClick={() => setRepoOpen(false)}>
            Cancel
          </button>
        </form>
      )}
    </div>
  );
}
