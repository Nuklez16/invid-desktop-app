// `--smoke-test=video` (src-tauri/src/smoke.rs): Cisco's codec downloads
// through the app, then a magenta tile is drawn over a button. The script
// (scripts/smoke-linux-video.sh) checks the screen shows magenta there and
// clicks it: the check passes when the click reaches the button underneath.
import { invoke } from "@tauri-apps/api/core";

export async function videoChecks(): Promise<string> {
  const started = performance.now();
  await invoke("voice_video_codec");
  const codec = `codec ready in ${Math.round(performance.now() - started)} ms`;
  const button = document.createElement("button");
  button.id = "under-the-tile";
  button.textContent = "Under the tile";
  Object.assign(button.style, { position: "fixed", left: "40px", top: "160px", width: "240px", height: "120px" });
  document.body.append(button);
  const clicked = new Promise<void>((resolve) => button.addEventListener("click", () => resolve(), { once: true }));
  const { left, top, width, height } = button.getBoundingClientRect();
  await invoke("smoke_tile", { rect: [left, top, width, height].map((n) => Math.round(n * devicePixelRatio)), colour: [255, 0, 255] });
  const timeout = new Promise<never>((_, reject) => setTimeout(() => reject(new Error("the click never reached the page")), 30000));
  await Promise.race([clicked, timeout]);
  return `${codec}; click passed through`;
}
