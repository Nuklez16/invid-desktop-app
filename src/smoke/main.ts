// The page of `--smoke-test` (src-tauri/src/smoke.rs): it draws text in the
// app's fonts and emoji through both the app's emoji font and the system's
// fallback, waits until that is painted, then reports by navigating to
// invid-smoke://ok, or invid-smoke://failed?reason=… when a font didn't load.
import "../styles/fonts.css";
import "../styles/tokens.css";
import "../styles/base.css";
import { shareChecks } from "./share";
import { videoChecks } from "./video";
import { voiceChecks } from "./voice";

const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const report = (path: string) => {
  document.getElementById("smoke-status")!.textContent = path;
  location.href = `invid-smoke://${path}`;
};

/** What the page's fonts are doing, for a failure's reason. */
const fontStates = () => [...document.fonts].map((face) => `${face.family.replace(/"/g, "")} ${face.status}`).join("; ");

async function run(): Promise<void> {
  // The stylesheet that declares the fonts may still be loading when this
  // module runs; until it is in, the page knows of no such fonts.
  if (document.readyState !== "complete") await new Promise((resolve) => addEventListener("load", resolve, { once: true }));
  const wanted: [string, string, string][] = [
    ["Inter", '16px "Inter Variable"', "Invid"],
    ["Invid Emoji", '16px "Invid Emoji"', "😀👍🏽🇦🇺"],
  ];
  let missing: string[] = [];
  const until = Date.now() + 10_000;
  do {
    missing = [];
    for (const [name, font, text] of wanted) {
      const faces = await document.fonts.load(font, text).catch(() => []);
      if (!faces.length || !document.fonts.check(font, text)) missing.push(name);
    }
    if (missing.length) await new Promise((resolve) => setTimeout(resolve, 250));
  } while (missing.length && Date.now() < until);
  await document.fonts.ready;
  // Two frames, then a moment more, so the glyphs above have been painted.
  await frame();
  await frame();
  await new Promise((resolve) => setTimeout(resolve, 750));
  if (missing.length) {
    report(`failed?reason=${encodeURIComponent(`not loaded: ${missing.join(", ")} (fonts: ${fontStates()}; stylesheets: ${document.styleSheets.length})`)}`);
    return;
  }
  if (new URLSearchParams(location.search).has("voice")) {
    document.getElementById("smoke-status")!.textContent = "Checking voice…";
    report(`ok?voice=${encodeURIComponent(await voiceChecks())}`);
    return;
  }
  if (new URLSearchParams(location.search).has("share")) {
    report(`ok?share=${encodeURIComponent(await shareChecks())}`);
    return;
  }
  if (new URLSearchParams(location.search).has("video")) {
    document.getElementById("smoke-status")!.textContent = "Checking video…";
    report(`ok?video=${encodeURIComponent(await videoChecks())}`);
    return;
  }
  report("ok");
}

run().catch((failure: unknown) => report(`failed?reason=${encodeURIComponent(String(failure))}`));
