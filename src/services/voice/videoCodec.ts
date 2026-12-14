// Screen share video on Linux needs Cisco's OpenH264, which the app
// downloads from Cisco the first time (src-tauri/src/video_codec.rs).
// Windows decodes with the system's own codec, so this is Linux only.
import { invoke, isTauri } from "@tauri-apps/api/core";
import { onLinux } from "../../app/platform.ts";
import { errorMessage } from "../../components/ui";

let ready: Promise<void> | null = null;

/** Resolves once the codec can be used; a failure lets the next call try again. */
export function videoCodec(): Promise<void> {
  if (!isTauri() || !onLinux) return Promise.resolve();
  ready ??= invoke<void>("voice_video_codec").catch((failure: unknown) => {
    ready = null;
    throw new Error(errorMessage(failure, "Couldn't get the video codec from Cisco."));
  });
  return ready;
}
