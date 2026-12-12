import { ApiError, fetchMedia, request, type RequestOptions } from "./client";

interface Tokens {
  accessToken: string;
  refreshToken: string;
}

export interface User {
  id: number;
  username: string;
}

export interface SignedIn extends Tokens {
  user: User;
}

export interface Challenge {
  status: "TWOFA_REQUIRED";
  ticket: string;
  method: "email" | "google";
}

export function signIn(username: string, password: string): Promise<Challenge | SignedIn> {
  return request("/auth/login", { body: { username, password } });
}

export function verifyCode(ticket: string, code: string): Promise<SignedIn> {
  return request("/auth/verify-2fa", { body: { ticket, code } });
}

// "Remember me" keeps the rotating refresh token and the account name for the
// next launch. Access tokens stay in memory.
const STORE_KEY = "invid.session";

function readStored(): { refreshToken: string; user: User } | null {
  try {
    const stored = JSON.parse(localStorage.getItem(STORE_KEY) || "null");
    return stored?.refreshToken && stored.user?.username ? stored : null;
  } catch {
    return null;
  }
}

export class Session {
  readonly user: User;
  private tokens: Tokens;
  private refresh?: Promise<void>;
  private closing = false;
  private closed = false;

  constructor(auth: SignedIn, private readonly remember: boolean, private readonly onExpired: () => void) {
    if (!auth.accessToken || !auth.refreshToken || !auth.user?.username) {
      throw new Error("Invid returned an incomplete sign-in response.");
    }
    this.user = { id: Number(auth.user.id), username: auth.user.username };
    this.tokens = { accessToken: auth.accessToken, refreshToken: auth.refreshToken };
    this.store();
  }

  /** Resumes a remembered session. Null means the user has to log in. */
  static async restore(onExpired: () => void): Promise<Session | null> {
    const stored = readStored();
    if (!stored) return null;
    try {
      const tokens = await request<Tokens>("/auth/refresh", { body: { refreshToken: stored.refreshToken } });
      return new Session({ ...tokens, user: stored.user }, true, onExpired);
    } catch (error) {
      // A refused token is spent. A network failure leaves it for next launch.
      if (error instanceof ApiError && error.status === 401) localStorage.removeItem(STORE_KEY);
      return null;
    }
  }

  async request<T>(path: string, options: Omit<RequestOptions, "token"> = {}): Promise<T> {
    return this.authed((token) => request<T>(path, { ...options, token }), options.signal);
  }

  media(url: string, signal: AbortSignal): Promise<Blob> {
    return this.authed((token) => fetchMedia(url, token, signal), signal);
  }

  private async authed<T>(call: (token: string) => Promise<T>, signal?: AbortSignal): Promise<T> {
    if (this.closing || this.closed) throw new Error("This session has ended.");
    const { accessToken } = this.tokens;
    try {
      return await call(accessToken);
    } catch (error) {
      if (!(error instanceof ApiError) || error.status !== 401 || signal?.aborted || this.closing || this.closed) {
        throw error;
      }
    }

    if (accessToken === this.tokens.accessToken) {
      this.refresh ??= this.rotate().finally(() => { this.refresh = undefined; });
      await this.refresh;
    }
    if (this.closing || this.closed) throw new Error("This session has ended.");
    return call(this.tokens.accessToken);
  }

  private async rotate(): Promise<void> {
    try {
      const next = await request<Tokens>("/auth/refresh", { body: { refreshToken: this.tokens.refreshToken } });
      if (!next.accessToken || !next.refreshToken) throw new Error("Invid returned an incomplete session.");
      this.tokens = { accessToken: next.accessToken, refreshToken: next.refreshToken };
      this.store();
    } catch (error) {
      if (error instanceof ApiError && error.status === 401 && !this.closing) {
        this.clear();
        this.onExpired();
      }
      throw error;
    }
  }

  /**
   * Signs out on this computer whatever happens, then asks Invid.au to revoke
   * the session as best it can: offline, the remembered token is still gone.
   */
  async signOut(): Promise<void> {
    this.closing = true;
    try {
      // Wait for a rotating refresh token before asking the server to revoke it.
      await this.refresh?.catch(() => undefined);
      const { accessToken, refreshToken } = this.tokens;
      this.clear();
      await request("/auth/logout", { token: accessToken, body: { refreshToken } }).catch(() => undefined);
    } finally {
      this.closing = false;
    }
  }

  private store(): void {
    if (this.remember) {
      localStorage.setItem(STORE_KEY, JSON.stringify({ refreshToken: this.tokens.refreshToken, user: this.user }));
    } else {
      localStorage.removeItem(STORE_KEY);
    }
  }

  private clear(): void {
    this.closed = true;
    this.tokens = { accessToken: "", refreshToken: "" };
    localStorage.removeItem(STORE_KEY);
  }
}
