import { ApiError, request } from "./client";

interface Tokens {
  accessToken: string;
  refreshToken: string;
}

export interface SignedIn extends Tokens {
  user: { id: number | string; username: string };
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

export class Session {
  readonly user: SignedIn["user"];
  private tokens: Tokens;
  private refresh?: Promise<void>;
  private closing = false;
  private closed = false;

  constructor(auth: SignedIn, private readonly onExpired: () => void) {
    if (!auth.accessToken || !auth.refreshToken || !auth.user?.username) {
      throw new Error("Invid returned an incomplete sign-in response.");
    }
    this.user = auth.user;
    this.tokens = { accessToken: auth.accessToken, refreshToken: auth.refreshToken };
  }

  async get<T>(path: string, signal: AbortSignal): Promise<T> {
    if (this.closing || this.closed) throw new Error("This session has ended.");
    const { accessToken } = this.tokens;
    try {
      return await request<T>(path, { token: accessToken, signal });
    } catch (error) {
      if (!(error instanceof ApiError) || error.status !== 401 || signal.aborted || this.closing || this.closed) {
        throw error;
      }
    }

    if (accessToken === this.tokens.accessToken) {
      this.refresh ??= this.rotate().finally(() => { this.refresh = undefined; });
      await this.refresh;
    }
    if (this.closing || this.closed) throw new Error("This session has ended.");
    return request<T>(path, { token: this.tokens.accessToken, signal });
  }

  private async rotate(): Promise<void> {
    try {
      const next = await request<Tokens>("/auth/refresh", { body: { refreshToken: this.tokens.refreshToken } });
      if (!next.accessToken || !next.refreshToken) throw new Error("Invid returned an incomplete session.");
      this.tokens = next;
    } catch (error) {
      if (error instanceof ApiError && error.status === 401 && !this.closing) {
        this.clear();
        this.onExpired();
      }
      throw error;
    }
  }

  async signOut(): Promise<void> {
    this.closing = true;
    try {
      // Wait for a rotating refresh token before asking the server to revoke it.
      await this.refresh?.catch(() => undefined);
      await request("/auth/logout", {
        token: this.tokens.accessToken,
        body: { refreshToken: this.tokens.refreshToken },
      });
      this.clear();
    } finally {
      this.closing = false;
    }
  }

  private clear(): void {
    this.closed = true;
    this.tokens = { accessToken: "", refreshToken: "" };
  }
}
