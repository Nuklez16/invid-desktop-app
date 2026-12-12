import { render } from "preact";
import { App } from "./app/App";
import "./styles/fonts.css";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/shell.css";
import "./styles/messages.css";
import "./styles/voice/index.css";

// The window takes HTML drops (Tauri's own file drop is off), so a file let go
// anywhere no drop zone takes it would have the WebView open the file in place
// of the app, ending the session and any voice call. Drop zones accept drags
// themselves; everywhere else refuses them.
const refuseDrop = (event: DragEvent) => {
  if (event.defaultPrevented) return;
  event.preventDefault();
  if (event.dataTransfer) event.dataTransfer.dropEffect = "none";
};
window.addEventListener("dragover", refuseDrop);
window.addEventListener("drop", refuseDrop);

render(<App />, document.querySelector("#app")!);
