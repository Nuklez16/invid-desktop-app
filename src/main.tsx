import { render } from "preact";
import { App } from "./app/App";
import "./styles/fonts.css";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/shell.css";
import "./styles/messages.css";
import "./styles/voice.css";

render(<App />, document.querySelector("#app")!);
