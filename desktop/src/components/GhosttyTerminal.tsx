import { useEffect, useRef, useState } from "react";
import { CheckCircle2, LogOut, Square } from "lucide-react";
import {
  decodeBase64Bytes,
  transport,
  type PtyConnection,
} from "../api/transport";
import type { HandoffDto, TerminalFrame } from "../api/types";
import type { GhosttyTheme } from "../terminal/ghostty/core";
import { GhosttyTerminalSurface } from "../terminal/ghostty/surface";

// Estuary palette (styles/index.css), tuned for terminal contrast.
const GHOSTTY_DARK_THEME: GhosttyTheme = {
  foreground: { r: 228, g: 235, b: 239 },
  background: { r: 11, g: 18, b: 24 },
  cursor: { r: 79, g: 209, b: 197 },
  selectionBackground: "rgba(79, 209, 197, 0.28)",
  palette: [
    { r: 28, g: 40, b: 52 },
    { r: 250, g: 126, b: 126 },
    { r: 143, g: 220, b: 180 },
    { r: 246, g: 193, b: 91 },
    { r: 131, g: 168, b: 194 },
    { r: 183, g: 160, b: 240 },
    { r: 79, g: 209, b: 197 },
    { r: 183, g: 196, b: 205 },
    { r: 107, g: 125, b: 138 },
    { r: 255, g: 160, b: 160 },
    { r: 176, g: 236, b: 205 },
    { r: 250, g: 214, b: 140 },
    { r: 168, g: 198, b: 220 },
    { r: 208, g: 192, b: 250 },
    { r: 120, g: 226, b: 216 },
    { r: 244, g: 248, b: 250 },
  ],
};


interface GhosttyTerminalProps {
  project: string;
  runId: string;
  readyHandoff?: HandoffDto | null;
  /** Changing this value moves keyboard focus into the terminal. */
  focusKey?: number;
  onDetached?: () => void;
  onCancel?: () => void;
}

export function GhosttyTerminal({
  project,
  runId,
  readyHandoff,
  focusKey,
  onDetached,
  onCancel,
}: GhosttyTerminalProps) {
  const mountRef = useRef<HTMLDivElement | null>(null);
  const connRef = useRef<PtyConnection | null>(null);
  const surfaceRef = useRef<GhosttyTerminalSurface | null>(null);
  const [status, setStatus] = useState<"connecting" | "live" | "exited" | "error">("connecting");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [grid, setGrid] = useState<{ cols: number; rows: number }>({ cols: 100, rows: 30 });

  useEffect(() => {
    const mount = mountRef.current;
    if (!mount) return;
    let disposed = false;
    let surface: GhosttyTerminalSurface | null = null;
    let conn: PtyConnection | null = null;
    // Frames can arrive before `attachPty` resolves, and the terminal
    // answers their queries at once: hold what it sends until then.
    const pending: Array<(c: PtyConnection) => void> = [];
    const send = (op: (c: PtyConnection) => void) => {
      if (connRef.current) op(connRef.current);
      else if (!disposed) pending.push(op);
    };

    setStatus("connecting");
    setErrorMsg(null);

    void (async () => {
      try {
        surface = await GhosttyTerminalSurface.create(mount, {
          theme: GHOSTTY_DARK_THEME,
          font: {
            // No `ui-monospace`: Canvas font shorthand rejects the whole string.
            family: '"JetBrains Mono Variable", "JetBrains Mono", Menlo, monospace',
            size: 13,
          },
          visible: true,
          onData: (data) => send((c) => c.writeUtf8(data)),
          onBinary: (data) => send((c) => c.writeBinary(data)),
          onReply: (data) => send((c) => c.writeUtf8(data)),
          onResize: (cols, rows) => {
            setGrid({ cols, rows });
            send((c) => c.resize(cols, rows));
          },
          onSelectionChange: () => {},
          beforeKey: () => true,
          onLinkActivate: (url) => {
            if (url.startsWith("http://") || url.startsWith("https://")) {
              transport.openExternal(url);
            }
          },
        });
        if (disposed) {
          surface.dispose();
          return;
        }
        surfaceRef.current = surface;
        surface.fit();
        const cols = Math.max(20, surface.cols || 100);
        const rows = Math.max(8, surface.rows || 30);
        setGrid({ cols, rows });

        // Data frames are cut at byte limits, mid-character at times: one
        // streaming decoder carries partial characters across frames. A
        // snapshot starts the stream over.
        let decoder = new TextDecoder();
        let hydrated = false;
        const handleFrame = (frame: TerminalFrame) => {
          if (disposed || !surface) return;
          if (frame.type === "snapshot") {
            setStatus("live");
            decoder = new TextDecoder();
            const history = frame.history_b64
              ? new TextDecoder().decode(decodeBase64Bytes(frame.history_b64))
              : "";
            const screen = history + decoder.decode(decodeBase64Bytes(frame.data_b64), { stream: true });
            // Only the first snapshot resets: a later one (resize, overflow)
            // redraws the screen itself, and a reset would drop scrollback.
            if (hydrated) surface.write(screen);
            else surface.resetAndWrite(screen);
            hydrated = true;
          } else if (frame.type === "data") {
            setErrorMsg(null);
            surface.write(decoder.decode(decodeBase64Bytes(frame.data_b64), { stream: true }));
          } else if (frame.type === "exit") {
            setStatus("exited");
          } else if (frame.type === "error") {
            setStatus("error");
            setErrorMsg(frame.message);
          }
        };

        conn = await transport.attachPty(project, runId, cols, rows, handleFrame);
        if (disposed) {
          void conn.detach(false);
          surface.dispose();
          return;
        }
        connRef.current = conn;
        for (const op of pending.splice(0)) op(conn);
        surface.focus();
      } catch (err) {
        if (!disposed) {
          setStatus("error");
          setErrorMsg(err instanceof Error ? err.message : String(err));
        }
      }
    })();

    return () => {
      disposed = true;
      void connRef.current?.detach(false);
      connRef.current = null;
      surfaceRef.current = null;
      surface?.dispose();
    };
  }, [project, runId]);

  useEffect(() => {
    if (focusKey) surfaceRef.current?.focus();
  }, [focusKey]);

  const handleDetachToHost = async () => {
    const conn = connRef.current;
    if (!conn) return;
    if (!(await conn.detach(true))) {
      setErrorMsg("The agent hasn't started yet. Try again in a moment.");
      return;
    }
    if (connRef.current === conn) connRef.current = null;
    onDetached?.();
  };

  const handleFinishWithHandoff = () => {
    connRef.current?.finishWithHandoff();
  };

  const statusText = {
    connecting: "Connecting…",
    live: `Connected · ${grid.cols}×${grid.rows}`,
    exited: "The stage process exited",
    error: "Not connected",
  }[status];

  return (
    <div className="mr-term">
      <div className="mr-pane-head" style={{ minHeight: 40, fontWeight: 500 }}>
        <span className="mr-slate" style={{ fontSize: 13 }}>
          {status === "live" && <i className="mr-live-dot" />}
          {statusText}
        </span>
        <span style={{ display: "flex", gap: 6 }}>
          {readyHandoff && (
            <button type="button" className="mr-btn is-teal is-small" onClick={handleFinishWithHandoff}>
              <CheckCircle2 size={14} /> Finish stage
            </button>
          )}
          <button
            type="button"
            className="mr-btn is-ghost is-small"
            onClick={() => void handleDetachToHost()}
            disabled={status !== "live"}
            title="Close this view. The agent keeps running and you can come back to it here or in mr."
          >
            <LogOut size={14} /> Leave running
          </button>
          {onCancel && status === "live" && (
            <button type="button" className="mr-btn is-quiet is-small" onClick={onCancel}>
              <Square size={12} /> Stop
            </button>
          )}
        </span>
      </div>
      {errorMsg && <div className="mr-term-error">{errorMsg}</div>}
      <div ref={mountRef} className="mr-term-surface" data-testid="ghostty-terminal-surface" />
    </div>
  );
}
