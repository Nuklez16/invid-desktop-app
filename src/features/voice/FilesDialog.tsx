// A channel's files: the list, uploads and downloads.

import { useEffect, useRef, useState } from "preact/hooks";
import type { Confirm } from "../../components/confirm";
import { clockTime, dayLabel } from "../../components/time";
import { toastError } from "../../components/toast";
import { Dialog, EmptyState, errorMessage, Icon, IconButton, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { timedOut } from "../../services/voice/permissions";
import { UNSHARED_TEXT, type ChannelFile } from "../../services/voice/types";
import { WAITING_TEXT } from "./Chat";
import { act, formatBytes, iso } from "./util";

interface Upload {
  key: number;
  name: string;
  done: number;
  cancel: AbortController;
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

  function send(list: FileList | File[] | null | undefined) {
    for (const file of Array.from(list ?? [])) {
      const upload: Upload = { key: nextKey.current++, name: file.name, done: 0, cancel: new AbortController() };
      setUploads((current) => [...current, upload]);
      voice.uploadFile(channelId, file, (done) => {
        setUploads((current) => current.map((item) => (item.key === upload.key ? { ...item, done } : item)));
      }, upload.cancel.signal).catch((failure) => {
        if (!upload.cancel.signal.aborted) toastError(`Couldn't upload ${file.name}`, failure);
      }).finally(() => setUploads((current) => current.filter((item) => item.key !== upload.key)));
    }
  }

  const mayDelete = (file: ChannelFile) => file.uploader.id === state.me?.id || voice.canIn(channelId, "text.manage");
  // Uploading needs text.attach here, and is refused while timed out.
  const mayUpload = limit.enabled && voice.canIn(channelId, "text.attach") && !timedOut(state);

  return (
    <Dialog
      title={`Files in ${channel?.name ?? "channel"}`}
      onClose={onClose}
      footer={(
        <>
          <small class="vfiles__limit">{limit.enabled ? `Up to ${Math.floor(limit.maxBytes / 1048576)} MB a file. Everyone on the server can download them.` : "File transfer is switched off on this server."}</small>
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
        {uploads.map((upload) => (
          <div class="vfile vfile--upload" key={upload.key}>
            <Icon name="upload_file" />
            <span class="vfile__text">
              <strong>{upload.name}</strong>
              <progress max={1} value={upload.done} aria-label={`Uploading ${upload.name}`} />
            </span>
            <small>{Math.round(upload.done * 100)}%</small>
            <IconButton icon="close" label={`Cancel uploading ${upload.name}`} onClick={() => upload.cancel.abort()} />
          </div>
        ))}
        {files?.length === 0 && uploads.length === 0 && (
          <EmptyState icon="folder_open" title="No files here yet" sub={limit.enabled ? "Upload a file, or drop one here, to share it with the server." : "File transfer is switched off on this server."} />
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
                    <IconButton icon="download" label={`Download ${name}`} size="md" onClick={() => act(`Couldn't download ${name}`, voice.saveFile(file))} />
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
