//! What every desktop portal call needs first (portal_shortcuts.rs, and the
//! screen share's portal). An app installed from a .deb, .rpm or AppImage
//! isn't sandboxed, so the portal can't tell which app it is; registering
//! the app's ID lets the desktop remember what the person allowed it.
use tokio::sync::OnceCell;

pub const APP_ID: &str = "au.invid.desktop";

/// Registers once per run. Older portals (before 1.19) have no registry and
/// fall back to guessing; nothing else depends on it succeeding.
pub async fn register_app() {
    static REGISTERED: OnceCell<()> = OnceCell::const_new();
    REGISTERED
        .get_or_init(|| async {
            if let Ok(id) = ashpd::AppID::try_from(APP_ID) {
                let _ = ashpd::register_host_app(id).await;
            }
        })
        .await;
}
