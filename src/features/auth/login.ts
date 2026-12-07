import logo from "../../assets/brand/logo.svg";
import { errorMessage, loading } from "../../components/ui";
import { signIn, verifyCode, type Challenge, type SignedIn } from "../../services/api/auth";

export function loginPane(onSignIn: (auth: SignedIn) => void, notice = ""): HTMLElement {
  const pane = document.createElement("section");
  pane.className = "auth-pane panel";
  pane.setAttribute("aria-labelledby", "login-title");
  pane.innerHTML = `
    <div class="auth-heading">
      <img alt="" width="56" height="56">
      <h1 id="login-title">Log in</h1>
      <p>Welcome back, glhf.</p>
    </div>
    <form class="auth-form">
      <label>Username or email
        <input name="username" autocomplete="username" required placeholder="Enter your username or email">
      </label>
      <label>Password
        <input name="password" type="password" autocomplete="current-password" required placeholder="Enter your password">
      </label>
      <div class="form-message" role="alert"></div>
      <div class="auth-progress"></div>
      <button class="button button--primary button--large" type="submit">Log in</button>
    </form>
  `;
  pane.querySelector("img")!.src = logo;

  const title = pane.querySelector("h1")!;
  const subtitle = pane.querySelector("p")!;
  const form = pane.querySelector("form")!;

  function bindForm(challenge?: Challenge) {
    const error = form.querySelector<HTMLElement>(".form-message")!;
    const progress = form.querySelector(".auth-progress")!;
    const fields = Array.from(form.querySelectorAll<HTMLInputElement | HTMLButtonElement>("input, button"));
    const label = challenge ? "Verifying code…" : "Logging in…";
    error.textContent = challenge ? "" : notice;

    form.onsubmit = async (event) => {
      event.preventDefault();
      if (fields.some((field) => field.disabled)) return;
      const values = new FormData(form);
      const submit = form.querySelector<HTMLButtonElement>('button[type="submit"]')!;
      error.textContent = "";
      fields.forEach((field) => { field.disabled = true; });
      progress.replaceChildren(loading(label));

      try {
        const result = challenge
          ? await verifyCode(challenge.ticket, String(values.get("code")).trim())
          : await signIn(String(values.get("username")).trim(), String(values.get("password")));
        if ("status" in result) {
          title.textContent = "Two-factor authentication";
          subtitle.textContent = result.method === "email"
            ? "Enter the six-digit code sent to your email."
            : "Enter the six-digit code from your authenticator app.";
          form.innerHTML = `
            <label>Verification code
              <input name="code" required inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" maxlength="6">
            </label>
            <div class="form-message" role="alert"></div>
            <div class="auth-progress"></div>
            <button class="button button--primary button--large" type="submit">Verify code</button>
            <button class="button button--ghost" type="button">Back to log in</button>
          `;
          form.querySelector<HTMLButtonElement>('button[type="button"]')!.onclick = () => {
            const replacement = loginPane(onSignIn);
            pane.replaceWith(replacement);
            replacement.querySelector("input")!.focus();
          };
          bindForm(result);
          form.querySelector("input")!.focus();
        } else {
          onSignIn(result);
        }
      } catch (failure) {
        error.textContent = errorMessage(failure);
        submit.disabled = false;
        submit.focus();
      } finally {
        fields.forEach((field) => { field.disabled = false; });
        progress.replaceChildren();
      }
    };
  }

  bindForm();
  return pane;
}
