import { useEffect, useRef, useState } from "preact/hooks";
import logo from "../../assets/brand/logo.svg";
import { openSite } from "../../app/native";
import { errorMessage, Icon, Spinner } from "../../components/ui";
import { signIn, verifyCode, type Challenge, type SignedIn } from "../../services/api/auth";

interface Props {
  notice: string;
  onSignedIn: (auth: SignedIn, remember: boolean) => void;
}

export function Login({ notice, onSignedIn }: Props) {
  const [error, setError] = useState(notice);
  const [busy, setBusy] = useState("");
  const [reveal, setReveal] = useState(false);
  const [remember, setRemember] = useState(true);
  const [challenge, setChallenge] = useState<Challenge | null>(null);
  const username = useRef<HTMLInputElement>(null);
  const password = useRef<HTMLInputElement>(null);
  const code = useRef<HTMLInputElement>(null);

  useEffect(() => (challenge ? code : username).current?.focus(), [challenge]);

  async function submit(event: Event) {
    event.preventDefault();
    if (busy) return;
    setError("");
    try {
      if (challenge) {
        const value = code.current!.value.trim();
        if (!value) return setError("Enter your verification code.");
        setBusy("Verifying");
        onSignedIn(await verifyCode(challenge.ticket, value), remember);
        return;
      }
      const name = username.current!.value.trim();
      const secret = password.current!.value;
      if (!name || !secret) return setError(name ? "Enter your password." : "Enter your username or email.");
      setBusy("Logging in");
      const result = await signIn(name, secret);
      if ("status" in result) {
        setChallenge(result);
        setBusy("");
      } else {
        onSignedIn(result, remember);
      }
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy("");
    }
  }

  return (
    <div class="login">
      <div class="login__card">
        <div class="login__head">
          <img src={logo} alt="" />
          <h2 class="login__title">{challenge ? "Verify it's you" : "Log in"}</h2>
          <p>
            {!challenge
              ? "Welcome back, glhf."
              : challenge.method === "email"
                ? "Enter the code we emailed you."
                : "Enter the code from your authenticator app."}
          </p>
        </div>
        <div class="login__body">
          {error && (
            <div class="alert alert--danger" role="alert">
              <Icon name="error" />
              <span>{error}</span>
            </div>
          )}
          <form onSubmit={submit} novalidate>
            {challenge ? (
              <div class="field">
                <label for="auth-code">Verification code</label>
                <input
                  id="auth-code"
                  ref={code}
                  class="input input--lg"
                  inputMode="numeric"
                  autocomplete="one-time-code"
                  maxLength={12}
                />
              </div>
            ) : (
              <>
                <div class="field">
                  <label for="auth-login-username">Username or email</label>
                  <div class="field__control">
                    <input
                      id="auth-login-username"
                      ref={username}
                      class="input input--lg"
                      placeholder="Enter your username or email"
                      autocomplete="username"
                      autocapitalize="none"
                      spellcheck={false}
                    />
                    <Icon name="person" class="field__icon" />
                  </div>
                </div>
                <div class="field">
                  <label for="auth-login-password">Password</label>
                  <div class="field__control">
                    <input
                      id="auth-login-password"
                      ref={password}
                      class="input input--lg"
                      type={(reveal ? "text" : "password") as "text"}
                      placeholder="••••••••••"
                      autocomplete="current-password"
                    />
                    <button
                      type="button"
                      class="icon-button icon-button--md field__reveal"
                      aria-label={reveal ? "Hide password" : "Show password"}
                      aria-pressed={reveal}
                      onClick={() => setReveal(!reveal)}
                    >
                      <Icon name={reveal ? "visibility_off" : "visibility"} />
                    </button>
                  </div>
                </div>
                <div class="login__row">
                  <label class="check">
                    <input type="checkbox" checked={remember} onChange={(event) => setRemember(event.currentTarget.checked)} />
                    <span class="check__box"><Icon name="check" size={14} /></span>
                    <span>Remember me</span>
                  </label>
                  <button type="button" class="link" onClick={() => openSite("/forgotpassword")}>Forgot password?</button>
                </div>
              </>
            )}
            <button type="submit" class="button button--primary button--lg button--block">
              {challenge ? "Verify" : "Log in"}
              <Icon name="arrow_forward" />
            </button>
          </form>
          {challenge ? (
            <p class="login__alt">
              <button type="button" class="link" onClick={() => { setChallenge(null); setError(""); }}>Back to log in</button>
            </p>
          ) : (
            <>
              <div class="login__or overline"><span />or<span /></div>
              <p class="login__alt">
                New to Invid.au?{" "}
                <button type="button" class="link" onClick={() => openSite("/register")}>Create an account</button>
              </p>
            </>
          )}
          <p class="login__help">
            Need help? <button type="button" class="link link--quiet" onClick={() => openSite("/contact")}>Contact support</button>
          </p>
        </div>
        {busy && <div class="login__busy"><Spinner label={busy} /></div>}
      </div>
    </div>
  );
}
