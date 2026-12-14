// The system the app runs on, from the WebView's user agent: WebView2 on
// Windows, WebKitGTK on Linux. In a browser (tests, previews) neither is the
// desktop app; `isTauri()` tells those apart.

const agent = typeof navigator === "undefined" ? "" : navigator.userAgent;

export const onWindows = agent.includes("Windows");
export const onLinux = !onWindows && agent.includes("Linux");

/** "Windows NT 10.0", "Linux x86_64", or "Unknown", for diagnostics. */
export const systemName = (userAgent = agent): string =>
  /Windows NT [\d.]+/.exec(userAgent)?.[0] ??
  (userAgent.includes("Windows") ? "Windows" : (/Linux [\w]+/.exec(userAgent)?.[0] ?? (userAgent.includes("Linux") ? "Linux" : "Unknown")));
