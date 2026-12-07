import { useState } from "preact/hooks";
import { toastError } from "./toast";
import { Dialog } from "./ui";

export interface Confirm {
  title: string;
  body: string;
  label: string;
  run: () => Promise<unknown>;
}

export function ConfirmDialog({ confirm, onClose }: { confirm: Confirm; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  async function run() {
    setBusy(true);
    try {
      await confirm.run();
    } catch (failure) {
      toastError(`${confirm.label} failed`, failure);
    }
    onClose();
  }
  return (
    <Dialog
      title={confirm.title}
      onClose={onClose}
      footer={
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="button" class="button button--primary" disabled={busy} onClick={run}>{confirm.label}</button>
        </>
      }
    >
      <p class="dialog__text">{confirm.body}</p>
    </Dialog>
  );
}
