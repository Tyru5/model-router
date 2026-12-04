import { useState } from "react";
import { ShieldCheck } from "lucide-react";
import type { TrustReviewDto } from "../api/types";
import { Dialog } from "./Dialog";

interface TrustModalProps {
  review: TrustReviewDto;
  onApprove: () => void;
  onIgnore: () => void;
  busy: boolean;
}

export function TrustModal({ review, onApprove, onIgnore, busy }: TrustModalProps) {
  const [showRaw, setShowRaw] = useState(false);
  return (
    <Dialog
      title="Review this project's config"
      subtitle={
        <>
          {review.source} · <code>sha256:{review.digest.slice(0, 12)}</code>
        </>
      }
      onClose={onIgnore}
      dismissable={!busy}
      footer={
        <>
          <span className="mr-faint">Trust applies to this exact file. Any change asks again.</span>
          <button type="button" className="mr-btn is-ghost" onClick={onIgnore} disabled={busy}>
            Keep ignoring
          </button>
          <button type="button" className="mr-btn is-warn" onClick={onApprove} disabled={busy} autoFocus>
            <ShieldCheck size={15} /> Trust this config
          </button>
        </>
      }
    >
      <p className="mr-lede">
        This repository's <code>.model-router.toml</code> asks for things that need your approval. Until you trust
        it, these sections are ignored and everything else works normally.
      </p>
      {review.items.length > 0 && (
        <ul className="mr-bullets" style={{ marginTop: 14 }}>
          {review.items.map((item) => (
            <li key={item}>{item}</li>
          ))}
        </ul>
      )}
      <button type="button" className="mr-link" style={{ marginTop: 16 }} onClick={() => setShowRaw((v) => !v)}>
        {showRaw ? "Hide details" : "Show details"}
      </button>
      {showRaw && (
        <pre className="mr-pre" style={{ marginTop: 10 }}>
          {review.text}
        </pre>
      )}
    </Dialog>
  );
}
