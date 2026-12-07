import { mountApp } from "./app/shell";
import "./styles/fonts.css";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/shell.css";
import "./features/auth/login.css";
import "./features/messages/inbox.css";

const root = document.querySelector<HTMLElement>("#app");
if (root) mountApp(root);
