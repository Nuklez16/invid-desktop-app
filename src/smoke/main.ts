// The page of `--smoke-test` (src-tauri/src/smoke.rs): it draws text in the
// app's fonts and emoji through both the app's emoji font and the system's
// fallback, waits until that is painted, then reports by navigating to
// invid-smoke://ok, or invid-smoke://failed?reason=… when a font didn't load.
import "../styles/fonts.css";
import "../styles/tokens.css";
import "../styles/base.css";

const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const report = (path: string) => {
  document.getElementById("smoke-status")!.textContent = path;
  location.href = `invid-smoke://${path}`;
};

async function run(): Promise<void> {
  const loaded = async (font: string, text: string) => (await document.fonts.load(font, text)).length > 0;
  const missing: string[] = [];
  if (!(await loaded('16px "Inter Variable"', "Invid"))) missing.push("Inter");
  if (!(await loaded('16px "Invid Emoji"', "😀👍🏽🇦🇺"))) missing.push("Invid Emoji");
  await document.fonts.ready;
  // Two frames, then a moment more, so the glyphs above have been painted.
  await frame();
  await frame();
  await new Promise((resolve) => setTimeout(resolve, 750));
  if (missing.length) report(`failed?reason=${encodeURIComponent(`not loaded: ${missing.join(", ")}`)}`);
  else report("ok");
}

run().catch((failure: unknown) => report(`failed?reason=${encodeURIComponent(String(failure))}`));
