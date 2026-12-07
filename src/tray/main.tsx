import { render } from "preact";
import "../styles/fonts.css";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/tray.css";
import { TrayMenu } from "./TrayMenu";

render(<TrayMenu />, document.querySelector("#tray")!);
