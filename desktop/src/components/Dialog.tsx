import { useEffect, useRef, type ReactNode } from "react";
import { X } from "lucide-react";

/** Open dialogs, newest last: Escape closes only the top one. */
const openDialogs: object[] = [];

interface DialogProps {
  title: string;
  subtitle?: ReactNode;
  onClose: () => void;
  footer?: ReactNode;
  children: ReactNode;
  variant?: "default" | "wide" | "drawer";
  flush?: boolean;
  /** False while a request it started is in flight: it can't be closed. */
  dismissable?: boolean;
}

/** Joins the dialog stack: Escape calls `onClose` only while this layer is on top. */
export function useDialogLayer(onClose: () => void, dismissable = true) {
  const id = useRef({}).current;
  useEffect(() => {
    openDialogs.push(id);
    return () => {
      openDialogs.splice(openDialogs.indexOf(id), 1);
    };
  }, [id]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && dismissable && openDialogs[openDialogs.length - 1] === id) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, dismissable, id]);
}

export function Dialog({
  title,
  subtitle,
  onClose,
  footer,
  children,
  variant = "default",
  flush,
  dismissable = true,
}: DialogProps) {
  const close = () => {
    if (dismissable) onClose();
  };
  useDialogLayer(onClose, dismissable);

  return (
    <div
      className={`mr-scrim ${variant === "drawer" ? "is-drawer" : ""}`}
      onMouseDown={(e) => e.target === e.currentTarget && close()}
    >
      <div className={`mr-dialog ${variant === "default" ? "" : `is-${variant}`}`} role="dialog" aria-modal="true" aria-label={title}>
        <header>
          <div>
            <h2>{title}</h2>
            {subtitle && <p>{subtitle}</p>}
          </div>
          <button type="button" className="mr-icon-btn" onClick={close} disabled={!dismissable} aria-label="Close">
            <X size={16} />
          </button>
        </header>
        <div className={`mr-dialog-body ${flush ? "is-flush" : ""}`}>{children}</div>
        {footer && <footer>{footer}</footer>}
      </div>
    </div>
  );
}
