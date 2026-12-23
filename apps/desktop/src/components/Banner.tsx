import type { ReactNode } from "react";
import { AlertIcon, CloseIcon, InfoIcon } from "./Icons";

export function Banner({
  tone,
  children,
  onDismiss,
}: {
  tone: "warn" | "info" | "bad";
  children: ReactNode;
  onDismiss?: () => void;
}) {
  return (
    <div className="banner" data-tone={tone} role={tone === "info" ? "status" : "alert"}>
      {tone === "info" ? <InfoIcon size={18} /> : <AlertIcon size={18} />}
      <div className="banner-body">{children}</div>
      {onDismiss ? (
        <button type="button" className="icon-button small" aria-label="Dismiss" onClick={onDismiss}>
          <CloseIcon size={14} />
        </button>
      ) : null}
    </div>
  );
}
