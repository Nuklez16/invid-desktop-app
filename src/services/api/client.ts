import { isTauri } from "@tauri-apps/api/core";
import { fetch as nativeFetch } from "@tauri-apps/plugin-http";

export const SITE = "https://invid.au";

export class ApiError extends Error {
  constructor(public readonly status: number, message: string) {
    super(message);
  }
}

export interface RequestOptions {
  method?: "GET" | "POST" | "PATCH" | "DELETE";
  body?: object;
  token?: string;
  signal?: AbortSignal;
}

// The browser path is same-origin for local frontend tests. Native traffic
// uses the scoped Rust HTTP client and goes straight to Invid.au.
function send(path: string, init: RequestInit): Promise<Response> {
  return isTauri()
    ? nativeFetch(`${SITE}${path}`, { ...init, maxRedirections: 0 })
    : fetch(path, init);
}

function init(headers: Headers, { method, body, token, signal }: RequestOptions): RequestInit {
  if (body) headers.set("Content-Type", "application/json");
  if (token) headers.set("Authorization", `Bearer ${token}`);
  const timeout = AbortSignal.timeout(15_000);
  return {
    headers,
    method: method ?? (body ? "POST" : "GET"),
    body: body ? JSON.stringify(body) : undefined,
    signal: AbortSignal.any(signal ? [signal, timeout] : [timeout]),
    redirect: "error",
    credentials: "omit",
  };
}

export async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  let response: Response;
  try {
    response = await send(`/mobile${path}`, init(new Headers({ Accept: "application/json" }), options));
  } catch {
    if (options.signal?.aborted) throw new DOMException("Aborted", "AbortError");
    throw new ApiError(0, "Could not reach Invid. Check your connection and try again.");
  }

  if (response.status === 204) return undefined as T;
  const data = await response.json().catch(() => undefined);
  if (!response.ok || data?.success === false) {
    const message = [data?.error, data?.message].find((text) => typeof text === "string" && text);
    throw new ApiError(response.status, message || `Invid returned an error (${response.status}).`);
  }
  if (!data || typeof data !== "object") {
    throw new ApiError(response.status, "Invid returned an unexpected response.");
  }
  return data as T;
}

/**
 * Photos in a conversation are served from Invid.au behind the bearer token,
 * so an <img> cannot load them directly. Anything else (video and audio live
 * on signed storage URLs) is not fetched here.
 */
export async function fetchMedia(url: string, token: string, signal: AbortSignal): Promise<Blob> {
  const target = new URL(url, SITE);
  if (target.origin !== SITE || !target.pathname.startsWith("/mobile/messages/media/")) {
    throw new ApiError(0, "Unsupported media address.");
  }
  const response = await send(`${target.pathname}${target.search}`, init(new Headers(), { token, signal }));
  if (!response.ok) throw new ApiError(response.status, "Could not load the photo.");
  return response.blob();
}
