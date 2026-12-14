import { useEffect, useState } from "preact/hooks";
import { recordDiagnostic } from "../services/diagnostics";
import { errorMessage, Icon } from "./ui";

/** A button on a toast, such as "Show in folder". */
export interface ToastAction {
  label: string;
  run: () => void;
}

interface Toast {
  title: string;
  message: string;
  danger: boolean;
  success?: boolean;
  action?: ToastAction;
}

let show: (toast: Toast | null) => void = () => undefined;
let timer: ReturnType<typeof setTimeout> | undefined;

export function toast(title: string, message = "", danger = false): void {
  present({ title, message, danger });
}

/** Something finished, such as an upload or a download, with an optional button. */
export function toastDone(title: string, message = "", action?: ToastAction): void {
  present({ title, message, danger: false, success: true, action });
}

function present(next: Toast): void {
  // Kept for Copy diagnostics, which redacts it again when the report is made.
  recordDiagnostic(next.danger ? "error" : "toast", next.message ? `${next.title}: ${next.message}` : next.title);
  clearTimeout(timer);
  show(next);
  // A toast with a button stays longer, so there is time to reach it.
  timer = setTimeout(() => show(null), next.action ? 8_000 : 5_000);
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
          <Icon
            name={current.danger ? "error" : current.success ? "check_circle" : "info"}
            class={current.danger ? "toast__icon--danger" : current.success ? "toast__icon--success" : "toast__icon"}
          />
          <span class="toast__text">
            <strong>{current.title}</strong>
            {current.message && <span>{current.message}</span>}
            {current.action && (
              <button
                type="button"
                class="toast__action"
                onClick={() => {
                  current.action!.run();
                  clearTimeout(timer);
                  setCurrent(null);
                }}
              >
                {current.action.label}
              </button>
            )}
          </span>
        </div>
      )}
    </div>
  );
}
