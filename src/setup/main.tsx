import { render } from "preact";
import { Setup } from "./Setup";
import "../styles/fonts.css";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/shell.css";
import "../styles/setup.css";

render(<Setup />, document.querySelector("#app")!);
