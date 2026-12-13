//! Opening web links from the app (a channel's description, for example) in
//! the person's browser. The WebView checks links before showing them; this
//! checks again, since anything the WebView sends could be forged.

use std::process::Command;

use tauri::Url;

/// Longer addresses are refused, as the WebView refuses to show them as links.
const LINK_MAX: usize = 2048;

/// The address to open for `link`, or None unless it is a plain http or https
/// address with a host and no user name or password.
pub fn web_link(link: &str) -> Option<Url> {
    if link.is_empty() || link.len() > LINK_MAX || link.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let url = Url::parse(link).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none();
    (plain && url.as_str().len() <= LINK_MAX).then_some(url)
}

/// Opens an address with the system's handler for it. Callers check the
/// address first: only https://invid.au pages and checked web links get here.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };

    command.spawn().map(|_| ()).map_err(|error| error.to_string())
}

/// Opens a web link in the person's browser.
#[tauri::command]
pub fn open_external(url: String) -> Result<(), String> {
    let url = web_link(&url).ok_or_else(|| "Unsupported link".to_string())?;
    open_in_browser(url.as_str())
}

#[cfg(test)]
mod tests {
    use super::web_link;

    #[test]
    fn allows_http_and_https() {
        assert_eq!(web_link("https://invid.au/rules").unwrap().as_str(), "https://invid.au/rules");
        assert_eq!(web_link("http://example.com/a?b=1#c").unwrap().as_str(), "http://example.com/a?b=1#c");
        assert_eq!(web_link("HTTPS://Example.COM").unwrap().as_str(), "https://example.com/");
        assert_eq!(web_link("https://xn--bcher-kva.de/").unwrap().host_str(), Some("xn--bcher-kva.de"));
        assert_eq!(web_link("https://bücher.de/").unwrap().host_str(), Some("xn--bcher-kva.de"));
        assert!(web_link("https://127.0.0.1:8080/x").is_some());
    }

    #[test]
    fn refuses_other_schemes() {
        for link in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "file://C:/Windows/win.ini",
            "ftp://example.com/",
            "mailto:a@example.com",
            "ms-settings:",
            "smb://server/share",
            "//example.com",
            "example.com",
            "",
        ] {
            assert!(web_link(link).is_none(), "{link}");
        }
    }

    #[test]
    fn refuses_credentials_and_missing_hosts() {
        assert!(web_link("https://user:pw@example.com/").is_none());
        assert!(web_link("https://user@example.com/").is_none());
        assert!(web_link("https://").is_none());
        assert!(web_link("https:").is_none());
    }

    #[test]
    fn refuses_control_characters_and_whitespace() {
        assert!(web_link("https://example.com/\u{0}").is_none());
        assert!(web_link("https://example.com/\nx").is_none());
        assert!(web_link("https://example.com/\u{7f}").is_none());
        assert!(web_link("https://example.com/\u{85}").is_none());
        assert!(web_link("https://example.com/ x").is_none());
        assert!(web_link(" https://example.com/").is_none());
        assert!(web_link("https://example.com/\u{3000}").is_none());
    }

    #[test]
    fn refuses_long_links() {
        let long = format!("https://example.com/{}", "x".repeat(2048));
        assert!(web_link(&long).is_none());
        let fine = format!("https://example.com/{}", "x".repeat(1000));
        assert!(web_link(&fine).is_some());
    }

    #[test]
    fn quotes_never_reach_the_command_line() {
        // Opened through rundll32 on Windows: quotes are percent-encoded.
        let url = web_link("https://example.com/a\"b?c=\"d\"#\"e").unwrap();
        assert!(!url.as_str().contains('"'));
    }
}
