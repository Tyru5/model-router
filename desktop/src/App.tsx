import { useEffect } from "react";
import { AlertCircle, CheckCircle2, Info, LoaderCircle, X } from "lucide-react";
import { transport } from "./api/transport";
import { ApplyModal } from "./components/ApplyModal";
import { QuitModal } from "./components/QuitModal";
import { ShipModal } from "./components/ShipModal";
import { TrustModal } from "./components/TrustModal";
import { Dialog } from "./components/Dialog";
import { useAppStore } from "./store/useAppStore";
import { HarnessesView } from "./views/HarnessesView";
import { NewRunView } from "./views/NewRunView";
import { RunView } from "./views/RunView";
import { Sidebar } from "./views/Sidebar";
import { WorkflowsView } from "./views/WorkflowsView";

export function App() {
  const {
    view,
    bootstrap,
    handleStreamFrame,
    preview,
    closePreview,
    trustModal,
    approveTrust,
    dismissTrustModal,
    shipModal,
    executeShip,
    confirmShipStage,
    closeShipModal,
    applyModal,
    executeApply,
    closeApplyModal,
    quitModal,
    confirmQuit,
    closeQuitModal,
    openQuitCheck,
    busy,
    toast,
    clearToast,
  } = useAppStore();

  useEffect(() => {
    void bootstrap();
    return transport.subscribeEvents((frame) => handleStreamFrame(frame));
  }, [bootstrap, handleStreamFrame]);

  // Closing the window with runs or terminals live asks first.
  useEffect(() => transport.onQuitRequested(() => void openQuitCheck()), [openQuitCheck]);

  useEffect(() => {
    if (!toast || toast.kind === "error") return;
    const t = window.setTimeout(clearToast, 5000);
    return () => window.clearTimeout(t);
  }, [toast, clearToast]);

  const ToastIcon = toast?.kind === "error" ? AlertCircle : toast?.kind === "success" ? CheckCircle2 : Info;

  return (
    <div className="mr">
      <Sidebar />

      <main className="mr-main">
        {view === "new" && <NewRunView />}
        {view === "runs" && <RunView />}
        {view === "workflows" && <WorkflowsView />}
        {view === "harnesses" && <HarnessesView />}
      </main>

      {busy && !toast && (
        <div className="mr-busy" role="status">
          <LoaderCircle size={14} className="mr-spin" /> {busy}
        </div>
      )}

      {toast && (
        <div className={`mr-toast is-${toast.kind}`} role={toast.kind === "error" ? "alert" : "status"}>
          <ToastIcon size={16} />
          <span>{toast.text}</span>
          <button type="button" className="mr-icon-btn" onClick={clearToast} aria-label="Dismiss">
            <X size={14} />
          </button>
        </div>
      )}

      {preview && (
        <Dialog
          variant="drawer"
          flush
          title={`Preview · ${preview.workflow}`}
          subtitle="The exact commands each stage will run. No model was called and keys are redacted."
          onClose={closePreview}
        >
          <pre className="mr-pre is-flush">{preview.text}</pre>
        </Dialog>
      )}

      {trustModal && (
        <TrustModal
          review={trustModal}
          onApprove={() => void approveTrust()}
          onIgnore={dismissTrustModal}
          busy={busy !== null}
        />
      )}

      {shipModal && (
        <ShipModal
          plan={shipModal}
          onConfirm={(digest) =>
            void (shipModal.stage_confirmation ? confirmShipStage(digest) : executeShip(digest))
          }
          onCancel={closeShipModal}
          busy={busy !== null}
        />
      )}

      {applyModal && (
        <ApplyModal
          plan={applyModal}
          onApply={(checkOnly) => void executeApply(checkOnly)}
          onCancel={closeApplyModal}
          busy={busy !== null}
        />
      )}

      {quitModal && (
        <QuitModal
          status={quitModal}
          onLeaveRunning={() => void confirmQuit(true)}
          onStopAll={() => void confirmQuit(false)}
          onCancel={closeQuitModal}
        />
      )}
    </div>
  );
}
