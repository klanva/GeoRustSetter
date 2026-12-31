import React from "react";
import { AlertCircle, AlertTriangle, CheckCircle2, Info, X } from "lucide-react";
import { useAppStore } from "../store/useAppStore";

export const ToastContainer: React.FC = () => {
  const toasts = useAppStore((s) => s.toasts);
  const dismissToast = useAppStore((s) => s.dismissToast);

  if (toasts.length === 0) return null;

  return (
    <div
      aria-live="polite"
      aria-atomic="false"
      className="fixed bottom-9 right-4 z-40 flex flex-col gap-2 max-w-sm pointer-events-none"
    >
      {toasts.map((toast) => {
        const accent =
          toast.kind === "success"
            ? "var(--tagged)"
            : toast.kind === "warning"
              ? "var(--dirty)"
              : toast.kind === "error"
                ? "var(--danger)"
                : "var(--primary-text)";

        const Icon =
          toast.kind === "success"
            ? CheckCircle2
            : toast.kind === "warning"
              ? AlertTriangle
              : toast.kind === "error"
                ? AlertCircle
                : Info;

        return (
          <div
            key={toast.id}
            role="status"
            className="pointer-events-auto flex items-start gap-2.5 px-3 py-2 rounded-md border text-xs"
            style={{
              backgroundColor: "var(--surface)",
              borderColor: accent,
              boxShadow: "var(--shadow-md)",
            }}
          >
            <Icon
              className="w-4 h-4 mt-0.5 shrink-0"
              strokeWidth={2}
              style={{ color: accent }}
              aria-hidden="true"
            />
            <div className="flex-1 min-w-0">
              <div className="font-semibold">{toast.title}</div>
              {toast.detail && (
                <div className="text-[11px] font-mono-num mt-0.5" style={{ color: "var(--muted)" }}>
                  {toast.detail}
                </div>
              )}
            </div>
            <button
              type="button"
              onClick={() => dismissToast(toast.id)}
              aria-label="Dismiss notification"
              className="p-0.5 rounded hover:bg-[var(--hover)]"
              style={{ color: "var(--muted)" }}
            >
              <X className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
            </button>
          </div>
        );
      })}
    </div>
  );
};
