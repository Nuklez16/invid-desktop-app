import logo from "../assets/brand/logo.svg";
import { button, errorMessage, loading } from "../components/ui";
import { loginPane } from "../features/auth/login";
import { inbox } from "../features/messages/inbox";
import { Session, type SignedIn } from "../services/api/auth";

type Page = "home" | "messages";

export function mountApp(root: HTMLElement): void {
  let view: AbortController | undefined;

  function renderLogin(notice = "", focus = false) {
    view?.abort();
    root.className = "app app--signed-out";
    const pane = loginPane(renderSignedIn, notice);
    root.replaceChildren(pane);
    if (focus) pane.querySelector("input")!.focus();
  }

  function renderSignedIn(auth: SignedIn) {
    const session = new Session(auth, () => renderLogin("Your session expired. Log in again.", true));
    root.className = "app";

    const header = document.createElement("header");
    header.className = "topbar";
    header.innerHTML = `
      <div class="brand">
        <img alt="" width="28" height="28">
        <span>Invid<span class="brand-accent">.au</span></span>
      </div>
      <nav aria-label="Main navigation"></nav>
      <div class="account"></div>
    `;
    header.querySelector("img")!.src = logo;
    const nav = header.querySelector("nav")!;
    const home = button("Home", "nav");
    const messages = button("Messages", "nav");
    nav.append(home, messages);

    const account = header.querySelector(".account")!;
    const username = document.createElement("span");
    username.className = "username";
    username.textContent = session.user.username;
    const signOut = button("Log out", "ghost");
    account.append(username, signOut);

    const status = document.createElement("div");
    status.className = "session-status";
    const content = document.createElement("div");
    content.className = "app-content";
    root.replaceChildren(header, status, content);

    function navigate(page: Page) {
      view?.abort();
      view = new AbortController();
      for (const [key, control] of [["home", home], ["messages", messages]] as const) {
        if (page === key) control.setAttribute("aria-current", "page");
        else control.removeAttribute("aria-current");
      }

      if (page === "messages") {
        content.replaceChildren(inbox(session, view.signal));
      } else {
        const section = document.createElement("section");
        section.className = "workspace home";
        section.innerHTML = `
          <header class="page-heading"><h1 tabindex="-1">Home</h1></header>
          <div class="panel home-panel">
            <h2>Direct messages</h2>
            <p>Read your Invid conversations.</p>
          </div>
        `;
        const open = button("Open inbox", "primary");
        open.onclick = () => navigate("messages");
        section.querySelector(".home-panel")!.append(open);
        content.replaceChildren(section);
      }
      content.querySelector("h1")!.focus();
    }

    home.onclick = () => navigate("home");
    messages.onclick = () => navigate("messages");

    signOut.onclick = async () => {
      signOut.disabled = true;
      status.replaceChildren(loading("Logging out…"));
      try {
        await session.signOut();
        renderLogin("", true);
      } catch (failure) {
        const error = document.createElement("p");
        error.className = "form-message";
        error.setAttribute("role", "alert");
        error.textContent = errorMessage(failure);
        status.replaceChildren(error);
        signOut.disabled = false;
      }
    };

    navigate("messages");
  }

  renderLogin();
}
