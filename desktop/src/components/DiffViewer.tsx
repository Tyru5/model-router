import { useMemo, useState } from "react";
import { FileCode2 } from "lucide-react";
import type { DiffFileDto } from "../api/types";

interface ParsedFileDiff {
  path: string;
  lines: string[];
  additions: number;
  deletions: number;
}

function splitPatchByFile(patch: string): ParsedFileDiff[] {
  if (!patch.trim()) return [];
  const rawSections = patch.split(/(?=^diff --git )/m).filter((s) => s.trim().length > 0);
  return rawSections.map((section) => {
    const lines = section.split("\n");
    const first = lines[0] ?? "";
    const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(first);
    const path = match ? match[2]! : first.replace(/^diff --git /, "") || "patch";
    let additions = 0;
    let deletions = 0;
    for (const line of lines) {
      if (line.startsWith("+") && !line.startsWith("+++")) additions += 1;
      else if (line.startsWith("-") && !line.startsWith("---")) deletions += 1;
    }
    return { path, lines, additions, deletions };
  });
}

function lineClass(line: string): string {
  if (line.startsWith("+++ ") || line.startsWith("--- ") || line.startsWith("diff --git") || line.startsWith("index "))
    return "is-meta";
  if (line.startsWith("+")) return "is-add";
  if (line.startsWith("-")) return "is-del";
  if (line.startsWith("@@")) return "is-hunk";
  return "";
}

interface DiffViewerProps {
  files?: DiffFileDto[];
  patch: string;
  note?: string | null;
}

export function DiffViewer({ files, patch, note }: DiffViewerProps) {
  const sections = useMemo(() => splitPatchByFile(patch), [patch]);
  const hasPatch = sections.length > 0;
  const filesByPath = useMemo(() => {
    const index = new Map<string, DiffFileDto>();
    if (!hasPatch || !files) return index;
    for (const file of files) {
      if (!index.has(file.path)) index.set(file.path, file);
    }
    return index;
  }, [files, hasPatch]);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);

  if (!hasPatch) {
    return (
      <div className="mr-term-placeholder">
        <FileCode2 size={22} />
        <p>{note ?? "No file changes yet."}</p>
      </div>
    );
  }

  const visible = selectedFile ? sections.filter((s) => s.path === selectedFile) : sections;

  return (
    <div className="mr-diff">
      <div className="mr-diff-files">
        {sections.map((s) => {
          const meta = filesByPath.get(s.path);
          const active = selectedFile === s.path;
          return (
            <button
              key={s.path}
              type="button"
              className={active ? "is-on" : ""}
              onClick={() => setSelectedFile(active ? null : s.path)}
              title={meta ? `${meta.status} ${s.path}` : s.path}
            >
              <span className="path">{s.path}</span>
              <span>
                <span className="mr-add">+{s.additions}</span> <span className="mr-del">−{s.deletions}</span>
              </span>
            </button>
          );
        })}
      </div>
      <div className="mr-diff-body">
        {visible.map((sec) => (
          <div key={sec.path} className="mr-diff-file">
            <header>
              <span>{sec.path}</span>
              <span>
                <span className="mr-add">+{sec.additions}</span> <span className="mr-del">−{sec.deletions}</span>
              </span>
            </header>
            <div style={{ overflowX: "auto" }}>
              {sec.lines.map((line, i) => (
                <div key={i} className={`mr-diff-line ${lineClass(line)}`}>
                  {line || " "}
                </div>
              ))}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
