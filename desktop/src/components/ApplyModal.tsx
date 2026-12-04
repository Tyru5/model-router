import type { ApplyPlanDto } from "../api/types";
import { Dialog } from "./Dialog";

interface ApplyModalProps {
  plan: ApplyPlanDto;
  onApply: (checkOnly: boolean) => void;
  onCancel: () => void;
  /** A request is in flight: a second click must not apply twice. */
  busy: boolean;
}

export function ApplyModal({ plan, onApply, onCancel, busy }: ApplyModalProps) {
  return (
    <Dialog
      variant="wide"
      flush
      title="Apply changes to your checkout"
      subtitle={`${plan.files.length} ${plan.files.length === 1 ? "file" : "files"} from the run's worktree`}
      onClose={onCancel}
      dismissable={!busy}
      footer={
        <>
          <span className="mr-faint">Check first to see whether the patch applies cleanly. Nothing is committed.</span>
          <button type="button" className="mr-btn is-ghost" onClick={onCancel} disabled={busy}>
            Cancel
          </button>
          <button type="button" className="mr-btn is-ghost" onClick={() => onApply(true)} disabled={busy}>
            Check only
          </button>
          <button type="button" className="mr-btn is-teal" onClick={() => onApply(false)} disabled={busy}>
            Apply
          </button>
        </>
      }
    >
      <pre className="mr-pre is-flush">{plan.preview}</pre>
    </Dialog>
  );
}
