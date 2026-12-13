import { useEffect, useState } from "preact/hooks";
import { recordDiagnostic } from "../services/diagnostics";
import { errorMessage, Icon } from "./ui";

interface Toast {
  title: string;
  message: string;
  danger: boolean;
}

let show: (toast: Toast | null) => void = () => undefined;
let timer: ReturnType<typeof setTimeout> | undefined;

export function toast(title: string, message = "", danger = false): void {
  // Kept for Copy diagnostics, which redacts it again when the report is made.
  recordDiagnostic(danger ? "error" : "toast", message ? `${title}: ${message}` : title);
  clearTimeout(timer);
  show({ title, message, danger });
  timer = setTimeout(() => show(null), 5_000);
}

/** A failure's toast. Native commands reject with plain strings, so those are read too. */
export const toastError = (title: string, error: unknown) =>
  toast(title, error instanceof Error || typeof error === "string" ? errorMessage(error) : "", true);

export function Toasts() {
  const [current, setCurrent] = useState<Toast | null>(null);
  useEffect(() => {
    show = setCurrent;
    return () => { show = () => undefined; };
  }, []);
  // The live region stays mounted so screen readers hear each new toast.
  return (
    <div class="toast-region" role="status" aria-live="polite">
      {current && (
        <div class="toast">
          <Icon name={current.danger ? "error" : "info"} class={current.danger ? "toast__icon--danger" : "toast__icon"} />
          <span class="toast__text">
            <strong>{current.title}</strong>
            {current.message && <span>{current.message}</span>}
          </span>
        </div>
      )}
    </div>
  );
}
