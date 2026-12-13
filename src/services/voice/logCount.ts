// The server log's new count, for the badge on More and beside "Server log"
// in its menu.

/** How the log stands for the count: the log being open or its feed muted both count everything in it as read. */
export interface LogView {
  open: boolean;
  muted: boolean;
}

/** Whether everything in the log counts as read now, so the last entry is to be remembered as seen. */
export function logRead(view: LogView): boolean {
  return view.open || view.muted;
}

/** How many entries arrived after `seenSeq`: none while the log counts as read. */
export function newInLog(log: readonly { seq: number }[], seenSeq: number, view: LogView): number {
  if (logRead(view)) return 0;
  return log.filter((entry) => entry.seq > seenSeq).length;
}
