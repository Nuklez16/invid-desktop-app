// A channel's files: the list, uploads and downloads.

import { useEffect, useRef, useState } from "preact/hooks";
import { showDownload } from "../../app/native";
import type { Confirm } from "../../components/confirm";
import { toastDone, toastError } from "../../components/toast";
import { clockTime, dayLabel } from "../../components/time";
import { Dialog, EmptyState, errorMessage, Icon, IconButton, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { timedOut } from "../../services/voice/permissions";
import { describeUpload, uploadRefusal, type UploadFailure } from "../../services/voice/uploadFailure";
import { UNSHARED_TEXT, VoiceError, type ChannelFile } from "../../services/voice/types";
import { WAITING_TEXT } from "./Chat";
import { formatBytes, iso } from "./util";

interface Upload {
  key: number;
  file: File;
  done: number;
  cancel: AbortController;
  /** Set once it has failed; the row stays until it is dismissed or retried. */
  failure?: UploadFailure;
}

/**
 * A channel's files: upload, download and delete. Files can also be dropped
 * onto it. Uploads still going when it closes are cancelled.
 */
export function FilesDialog({ voice, state, channelId, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channelId: string;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const channel = state.channels.find((item) => item.id === channelId);
  const [files, setFiles] = useState<ChannelFile[] | null>(null);
  const [error, setError] = useState("");
  const [uploads, setUploadsState] = useState<Upload[]>([]);
  const uploadsRef = useRef<Upload[]>([]);
  const [over, setOver] = useState(false);
  const picker = useRef<HTMLInputElement>(null);
  const nextKey = useRef(1);
  const changed = state.filesChanged[channelId] ?? 0;
  const limit = state.fileLimit;
  const setUploads = (change: (current: Upload[]) => Upload[]) => {
    uploadsRef.current = change(uploadsRef.current);
    setUploadsState(uploadsRef.current);
  };

  useEffect(() => {
    let current = true;
    voice.listFiles(channelId).then(
      (loaded) => { if (current) { setFiles(loaded); setError(""); } },
      (failure) => { if (current) setError(errorMessage(failure)); },
    );
    return () => { current = false; };
  }, [channelId, changed, state.keysTick]);
  // The channel was deleted while its files were open.
  useEffect(() => {
    if (!channel) onClose();
  }, [channel]);
  useEffect(() => () => uploadsRef.current.forEach((upload) => upload.cancel.abort()), []);

  const update = (key: number, change: Partial<Upload>) => setUploads((current) => current.map((item) => (item.key === key ? { ...item, ...change } : item)));
  const fail = (upload: Upload, code: string, message: string) => {
    const failure = describeUpload(code, message, formatBytes(upload.file.size), limit);
    // A cancelled upload just goes.
    if (failure) update(upload.key, { failure });
    else setUploads((current) => current.filter((item) => item.key !== upload.key));
  };

  /** Starts an upload, or shows why the file can't go up. A finished one leaves; the list refreshes on its own. */
  function start(upload: Upload) {
    upload.cancel = new AbortController();
    const fresh = { ...upload, done: 0, failure: undefined };
    setUploads((current) => (current.some((item) => item.key === upload.key)
      ? current.map((item) => (item.key === upload.key ? fresh : item))
      : [...current, fresh]));
    const refusal = uploadRefusal(upload.file.size, limit);
    if (refusal) return fail(upload, refusal, "");
    voice.uploadFile(channelId, upload.file, (done) => update(upload.key, { done }), upload.cancel.signal).then(
      () => {
        setUploads((current) => current.filter((item) => item.key !== upload.key));
        toastDone(`Uploaded ${upload.file.name}`, "It's in this channel's files.");
      },
      (failure) => fail(upload, failure instanceof VoiceError ? failure.code : "", errorMessage(failure)),
    );
  }

  function send(list: FileList | File[] | null | undefined) {
    for (const file of Array.from(list ?? [])) {
      const upload: Upload = { key: nextKey.current++, file, done: 0, cancel: new AbortController() };
      start(upload);
    }
  }

  /** Saves a file, then says where it went, with a way to see it there. */
  function download(file: ChannelFile, name: string) {
    voice.saveFile(file).then(
      (path) => {
        if (!path) return toastDone(`Downloaded ${name}`);
        const saved = path.split(/[\\/]/).pop() ?? name;
        toastDone(`Downloaded ${name}`, saved === name ? "Saved to Downloads." : `Saved to Downloads as ${saved}.`, {
          label: "Show in folder",
          run: () => void showDownload(path).catch((failure) => toastError("Couldn't open the folder", failure)),
        });
      },
      (failure) => toastError(`Couldn't download ${name}`, failure),
    );
  }

  const dismiss = (upload: Upload) => setUploads((current) => current.filter((item) => item.key !== upload.key));

  const mayDelete = (file: ChannelFile) => file.uploader.id === state.me?.id || voice.canIn(channelId, "text.manage");
  // Uploading needs text.attach here, and is refused while timed out.
  const mayUpload = limit.enabled && voice.canIn(channelId, "text.attach") && !timedOut(state);

  return (
    <Dialog
      title={`Files in ${channel?.name ?? "channel"}`}
      onClose={onClose}
      footer={(
        <>
          {!limit.enabled && <small class="vfiles__limit">File transfer is switched off on this server.</small>}
          <button type="button" class="button button--ghost" onClick={onClose}>Close</button>
          <button type="button" class="button button--primary" disabled={!mayUpload} onClick={() => picker.current?.click()}><Icon name="upload" size={18} />Upload</button>
        </>
      )}
    >
      <div
        class={`vfiles${over ? " is-over" : ""}`}
        onDragOver={(event) => {
          if (!mayUpload || !event.dataTransfer?.types.includes("Files")) return;
          event.preventDefault();
          setOver(true);
        }}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(false);
        }}
        onDrop={(event) => {
          setOver(false);
          if (!mayUpload || !event.dataTransfer?.files.length) return;
          event.preventDefault();
          send(event.dataTransfer.files);
        }}
      >
        <input ref={picker} type="file" multiple hidden aria-label="Choose files to upload" onChange={(event) => { send(event.currentTarget.files); event.currentTarget.value = ""; }} />
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
        {!files && !error && <Spinner label="Loading files" />}
        {uploads.length > 0 && (
          <ul class="vfiles__uploads" aria-label="Uploads">
            {uploads.map((upload) => {
              const { file, failure } = upload;
              const percent = Math.round(upload.done * 100);
              return (
                <li class={`vfile vfile--upload${failure ? " is-failed" : ""}`} key={upload.key}>
                  <Icon name={failure ? "error" : "upload"} />
                  <span class="vfile__text">
                    <strong title={file.name}>{file.name}</strong>
                    {failure
                      ? <small class="vfile__error" role="alert">{failure.line}</small>
                      : (
                        <>
                          <progress max={100} value={percent} aria-label={`Uploading ${file.name}`} />
                          <small>{percent}% · {formatBytes(upload.done * file.size)} of {formatBytes(file.size)}</small>
                        </>
                      )}
                  </span>
                  {failure?.retry && <IconButton icon="refresh" label={`Retry ${file.name}`} size="md" onClick={() => start(upload)} />}
                  <IconButton
                    icon="close"
                    label={failure ? `Dismiss ${file.name}` : `Cancel uploading ${file.name}`}
                    size="md"
                    onClick={() => (failure ? dismiss(upload) : upload.cancel.abort())}
                  />
                </li>
              );
            })}
          </ul>
        )}
        {files?.length === 0 && uploads.length === 0 && (
          <EmptyState icon="folder_open" title="No files here yet" sub={limit.enabled ? "Upload a file or drop it here to share it with the server." : "File transfer is switched off on this server."} />
        )}
        {files && files.length > 0 && (
          <ul class="vfiles__list" aria-label="Files">
            {files.map((file) => {
              const opened = file.opened;
              const readable = opened?.status === "ok" || opened?.status === "plain";
              const name = opened?.status === "ok" ? opened.name : opened?.status === "plain" ? file.name
                : opened?.status === "waiting" ? WAITING_TEXT
                  : opened?.status === "failed" && opened.reason === "unshared" ? UNSHARED_TEXT : "This file can't be decrypted";
              const size = file.meta ? Math.max(0, file.size - 16) : file.size;
              return (
                <li class={`vfile${readable ? "" : " is-sealed"}`} key={file.id}>
                  <Icon name={readable ? "description" : "lock"} />
                  <span class="vfile__text">
                    <strong title={name}>{name}</strong>
                    <small>
                      {formatBytes(size)} · {file.uploader.username} · {dayLabel(iso(file.createdAt))} {clockTime(iso(file.createdAt))}
                      {opened?.status === "plain" && <span class="line__flag">Not encrypted</span>}
                      {opened?.status === "ok" && !opened.verified && <span class="line__flag is-warning"><Icon name="warning" size={14} />Uploader couldn't be verified</span>}
                    </small>
                  </span>
                  {readable && (
                    <IconButton icon="download" label={`Download ${name}`} size="md" onClick={() => download(file, name)} />
                  )}
                  {mayDelete(file) && (
                    <IconButton
                      icon="delete"
                      label={`Delete ${readable ? name : "this file"}`}
                      size="md"
                      onClick={() => onConfirm({ title: "Delete file", body: `Delete ${readable ? name : "this file"} for everyone on the server?`, label: "Delete", run: () => voice.deleteFile(file.id) })}
                    />
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
