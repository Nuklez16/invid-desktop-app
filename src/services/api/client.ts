import { isTauri } from "@tauri-apps/api/core";
import { fetch as nativeFetch } from "@tauri-apps/plugin-http";

const origin = "https://invid.au";

export class ApiError extends Error {
  constructor(public readonly status: number, message: string) {
    super(message);
  }
}

export async function request<T>(
  path: string,
  { body, token, signal }: { body?: object; token?: string; signal?: AbortSignal } = {},
): Promise<T> {
  const headers = new Headers({ Accept: "application/json" });
  if (body) headers.set("Content-Type", "application/json");
  if (token) headers.set("Authorization", `Bearer ${token}`);

  const timeout = AbortSignal.timeout(15_000);
  const init: RequestInit = {
    headers,
    method: body ? "POST" : "GET",
    body: body ? JSON.stringify(body) : undefined,
    signal: AbortSignal.any(signal ? [signal, timeout] : [timeout]),
    redirect: "error",
    credentials: "omit",
  };

  let response: Response;
  try {
    // The browser path is same-origin for local frontend tests. Native traffic
    // uses the scoped Rust HTTP client and goes straight to Invid.au.
    response = isTauri()
      ? await nativeFetch(`${origin}/mobile${path}`, { ...init, maxRedirections: 0 })
      : await fetch(`/mobile${path}`, init);
  } catch {
    throw new ApiError(0, "Could not reach Invid. Check your connection and try again.");
  }

  if (response.status === 204) return undefined as T;
  const data = await response.json().catch(() => undefined);
  if (!response.ok || data?.success === false) {
    throw new ApiError(
      response.status,
      typeof data?.error === "string" ? data.error : `Invid returned an error (${response.status}).`,
    );
  }
  if (!data || typeof data !== "object") {
    throw new ApiError(response.status, "Invid returned an unexpected response.");
  }
  return data as T;
}
