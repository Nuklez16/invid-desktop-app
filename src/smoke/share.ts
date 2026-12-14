// `--smoke-test=share` (src-tauri/src/smoke.rs): the share's own code picks
// the screen through the desktop's portal, captures and encodes it, and
// records the test tone's app (scripts/smoke-linux-share.sh plays it).
import { invoke } from "@tauri-apps/api/core";

export async function shareChecks(): Promise<string> {
  const soundFrom = new URLSearchParams(location.search).get("sound") ?? "paplay";
  // Desktops send a shared screen's frames when it changes: keep it changing.
  // A small moving part, as real screens change: a whole new picture every
  // frame would be a scene cut, and a keyframe, each time.
  const status = document.getElementById("smoke-status")!;
  const square = document.body.appendChild(document.createElement("div"));
  square.style.cssText = "position:fixed;left:24px;bottom:24px;width:64px;height:64px";
  let frame = 0;
  const tick = () => {
    status.textContent = `Checking screen sharing… ${frame++}`;
    square.style.background = `hsl(${(frame * 7) % 360} 60% 50%)`;
    animation = requestAnimationFrame(tick);
  };
  let animation = requestAnimationFrame(tick);
  try {
    return await invoke<string>("smoke_share", { soundFrom });
  } finally {
    cancelAnimationFrame(animation);
  }
}
