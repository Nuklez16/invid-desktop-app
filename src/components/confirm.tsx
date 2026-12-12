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

/** The words for a message that was deleted, in direct messages and voice chat alike. */
export const DELETED_TEXT = "This message was deleted";
/** A reply's preview when the message it answers was deleted. */
export const DELETED_REPLY_TEXT = "Original message was deleted";

/** The question before deleting a message. Holding Shift on Delete skips it. */
export const deleteMessageConfirm = (run: () => Promise<unknown>): Confirm => ({
  title: "Delete message",
  body: "Delete this message for everyone? Hold Shift when you click Delete to skip this question.",
  label: "Delete",
  run,
});
