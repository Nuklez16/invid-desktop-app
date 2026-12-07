import { useEffect, useState } from "preact/hooks";
import { Icon } from "./ui";

interface Toast {
  title: string;
  message: string;
  danger: boolean;
}

let show: (toast: Toast | null) => void = () => undefined;
let timer: ReturnType<typeof setTimeout> | undefined;

export function toast(title: string, message = "", danger = false): void {
  clearTimeout(timer);
  show({ title, message, danger });
  timer = setTimeout(() => show(null), 5_000);
}

export const toastError = (title: string, error: unknown) =>
  toast(title, error instanceof Error ? error.message : "", true);

export function Toasts() {
  const [current, setCurrent] = useState<Toast | null>(null);
  useEffect(() => {
    show = setCurrent;
    return () => { show = () => undefined; };
  }, []);
  if (!current) return null;
  return (
    <div class="toast" role="status">
      <Icon name={current.danger ? "error" : "info"} class={current.danger ? "toast__icon--danger" : "toast__icon"} />
      <span class="toast__text">
        <strong>{current.title}</strong>
        {current.message && <span>{current.message}</span>}
      </span>
    </div>
  );
}
