import { isTauri } from "@tauri-apps/api/core";
import { fetch as nativeFetch } from "@tauri-apps/plugin-http";

export const SITE = "https://invid.au";

export class ApiError extends Error {
  constructor(public readonly status: number, message: string) {
    super(message);
  }
}

export interface RequestOptions {
  method?: "GET" | "POST" | "PATCH" | "PUT" | "DELETE";
  body?: object;
  /** A multipart body (file uploads). The browser sets the boundary header. */
  form?: FormData;
  token?: string;
  signal?: AbortSignal;
  /** Milliseconds before the request gives up. Default 15 seconds. */
  timeout?: number;
}

// The browser path is same-origin for local frontend tests. Native traffic
// uses the scoped Rust HTTP client and goes straight to Invid.au.
function send(path: string, init: RequestInit, redirects = 0): Promise<Response> {
  return isTauri()
    ? nativeFetch(`${SITE}${path}`, { ...init, maxRedirections: redirects })
    : fetch(path, init);
}

function init(headers: Headers, { method, body, form, token, signal, timeout: ms = 15_000 }: RequestOptions): RequestInit {
  if (body) headers.set("Content-Type", "application/json");
  if (token) headers.set("Authorization", `Bearer ${token}`);
  const timeout = AbortSignal.timeout(ms);
  return {
    headers,
    method: method ?? (body || form ? "POST" : "GET"),
    body: form ?? (body ? JSON.stringify(body) : undefined),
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

const AVATARS = "/uploads/avatars/";
const avatars = new Map<string, Promise<string | null>>();

/**
 * Profile pictures are public on the site but sent with
 * `Cross-Origin-Resource-Policy: same-site`, so the WebView refuses them in an
 * <img>. They are fetched here instead and handed over as object URLs, kept
 * for the life of the window. Resolves null when the default picture applies.
 */
export function loadAvatar(url: string | null | undefined): Promise<string | null> {
  if (!url) return Promise.resolve(null);
  let target: URL;
  try {
    target = new URL(url, SITE);
  } catch {
    return Promise.resolve(null);
  }
  const path = target.pathname;
  if (target.origin !== SITE || !path.startsWith(AVATARS) || path === `${AVATARS}default.png`) {
    return Promise.resolve(null);
  }

  let loading = avatars.get(path);
  if (!loading) {
    // A replaced picture answers with a redirect to the current one.
    loading = send(path, { signal: AbortSignal.timeout(15_000), credentials: "omit" }, 3)
      .then(async (response) => {
        // The native client's blobs carry no type, so take it from the header.
        const type = response.headers.get("content-type")?.split(";")[0].trim().toLowerCase() ?? "";
        if (!response.ok || !type.startsWith("image/")) return null;
        return URL.createObjectURL(new Blob([await response.arrayBuffer()], { type }));
      })
      .catch(() => {
        avatars.delete(path);
        return null;
      });
    avatars.set(path, loading);
  }
  return loading;
}
