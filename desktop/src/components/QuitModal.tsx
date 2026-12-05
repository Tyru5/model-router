import { useState } from "react";
import type { QuitStatusDto } from "../api/types";
import { Dialog } from "./Dialog";

interface QuitModalProps {
  status: QuitStatusDto;
  onLeaveRunning: () => void;
  onStopAll: () => void;
  onCancel: () => void;
  /** Restarting into an installed update rather than quitting. */
  restart?: boolean;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

export function QuitModal({ status, onLeaveRunning, onStopAll, onCancel, restart }: QuitModalProps) {
  const verb = restart ? "restart" : "quit";
  // Shutdown takes a few seconds; a second click must not exit halfway.
  const [quitting, setQuitting] = useState(false);
  const quit = (action: () => void) => () => {
    setQuitting(true);
    action();
  };
  return (
    <Dialog
      title={restart ? "Restart to update?" : "Quit Model Router?"}
      onClose={onCancel}
      dismissable={!quitting}
      footer={
        <>
          <button type="button" className="mr-btn is-ghost" onClick={onCancel} disabled={quitting} autoFocus>
            Stay
          </button>
          {status.live_terminals > 0 && (
            <button type="button" className="mr-btn is-teal" onClick={quit(onLeaveRunning)} disabled={quitting}>
              {restart ? "Restart" : "Quit"}, keep terminals running
            </button>
          )}
          <button type="button" className="mr-btn is-danger" onClick={quit(onStopAll)} disabled={quitting}>
            Stop everything and {verb}
          </button>
        </>
      }
    >
      <p className="mr-lede">
        {status.active_runs === 0 && status.live_terminals === 0
          ? "Nothing is running."
          : `${plural(status.active_runs, "run is", "runs are")} still going, with ${plural(
              status.live_terminals,
              "live terminal",
              "live terminals",
            )}.`}
      </p>
      {status.live_terminals > 0 && (
        <p className="mr-note">
          Interactive stages can keep running in the background. Open the app again, or run <code>mr</code>, to pick
          them up where you left off.
        </p>
      )}
    </Dialog>
  );
}
