import { AlertTriangle, GitBranch } from "lucide-react";
import type { ShipPlanDto } from "../api/types";
import { DiffViewer } from "./DiffViewer";
import { Dialog } from "./Dialog";

interface ShipModalProps {
  plan: ShipPlanDto;
  onConfirm: (digest: string) => void;
  onCancel: () => void;
  /** A request is in flight: a second click must not ship twice. */
  busy: boolean;
}

export function ShipModal({ plan, onConfirm, onCancel, busy }: ShipModalProps) {
  const action = plan.pull_request ? "Commit, push, and open PR" : plan.push ? "Commit and push" : "Commit";
  return (
    <Dialog
      variant="wide"
      flush
      title="Ship these changes"
      subtitle={
        <>
          {plan.files.length} {plan.files.length === 1 ? "file" : "files"} from <code>{plan.base}</code> onto a new
          branch <code>{plan.branch}</code>
        </>
      }
      onClose={onCancel}
      dismissable={!busy}
      footer={
        <>
          <span className="mr-faint">Secrets are scanned and the plan is checked again right before the commit.</span>
          <button type="button" className="mr-btn is-ghost" onClick={onCancel} disabled={busy}>
            Cancel
          </button>
          <button type="button" className="mr-btn is-teal" onClick={() => onConfirm(plan.digest)} disabled={busy}>
            <GitBranch size={15} /> {action}
          </button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0 }}>
        <dl className="mr-facts" style={{ borderBottom: "1px solid var(--rule)" }}>
          <div>
            <dt>Commit message</dt>
            <dd>{plan.commit_message.split("\n")[0]}</dd>
          </div>
          <div>
            <dt>Push</dt>
            <dd>
              {plan.push_remote ? (
                <>
                  To <code>{plan.push_remote}</code>, after committing
                </>
              ) : (
                "No, the branch stays local"
              )}
            </dd>
          </div>
          <div>
            <dt>Pull request</dt>
            <dd>{plan.pull_request ? "Opened after pushing" : "No"}</dd>
          </div>
          {plan.warnings.map((w) => (
            <div key={w} className="is-tint-warn">
              <dt>
                <AlertTriangle size={13} style={{ display: "inline", marginRight: 4 }} />
                Warning
              </dt>
              <dd>{w}</dd>
            </div>
          ))}
          {plan.flagged_git_config.length > 0 && (
            <div className="is-tint-warn">
              <dt>
                <AlertTriangle size={13} style={{ display: "inline", marginRight: 4 }} />
                Git config
              </dt>
              <dd>
                This repo sets <code>{plan.flagged_git_config.join(", ")}</code>, which runs during commit or push.
              </dd>
            </div>
          )}
        </dl>
        {/* The diff is the plan's own start commit against its approved tree. */}
        {plan.patch ? (
          <>
            <details className="mr-plan-details">
              <summary>Full ship plan</summary>
              <pre className="mr-pre is-flush">{plan.preview}</pre>
            </details>
            <DiffViewer patch={plan.patch} />
          </>
        ) : (
          <pre className="mr-pre is-flush">{plan.preview}</pre>
        )}
      </div>
    </Dialog>
  );
}
