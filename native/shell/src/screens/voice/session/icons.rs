//! The servers' own icons, for the server rail and wherever else a server
//! has its face. Each is the last one its server had: at launch from this
//! computer, then from the server itself, and only while connected to it.
use super::*;
use crate::screens::voice::pictures;
use gpui::RenderImage;
use invid_core::{server_icon::FEATURE, text::ServerPicture};

/// One server's icon, and which one it is.
struct Icon {
    /// The server's identity: another one at the same address numbers its
    /// icons alike.
    server: String,
    path: String,
    picture: Arc<RenderImage>,
}

/// By the servers' addresses.
#[derive(Default)]
pub(super) struct Icons {
    shown: HashMap<String, Icon>,
    /// The one being fetched. A newer one waits for it.
    fetching: HashMap<String, Task<()>>,
    /// The one last asked for, and on which connection: one that didn't come
    /// is asked for again on the next.
    asked: HashMap<String, (u64, String, String)>,
}

impl Icons {
    /// Drops those of bookmarks that are gone.
    pub(super) fn retain(&mut self, known: impl Fn(&String) -> bool) {
        self.shown.retain(|address, _| known(address));
        self.fetching.retain(|address, _| known(address));
        self.asked.retain(|address, _| known(address));
    }

    pub(super) fn forget(&mut self, address: &str) {
        self.shown.remove(address);
        self.asked.remove(address);
    }
}

impl VoiceSession {
    /// A server's own icon, square: the last one it had, connected or not.
    /// None where its initials stand for it.
    pub fn icon_of(&self, address: &str) -> Option<Arc<RenderImage>> {
        self.icons.shown.get(address).map(|i| i.picture.clone())
    }

    /// Shows the icons kept on this computer. No server is asked.
    pub(super) fn load_icons(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.backend else { return };
        let job = b.discovery.server_icons();
        cx.spawn(async move |this, cx| {
            let kept = job.await;
            let _ = this.update(cx, |session, cx| {
                for icon in kept {
                    let known = session.saved.iter().any(|s| s.address == icon.address);
                    if let Some(picture) = pictures::image(&icon.picture).filter(|_| known) {
                        (session.icons.shown).entry(icon.address).or_insert(Icon {
                            server: icon.server,
                            path: icon.path,
                            picture,
                        });
                    }
                }
                // What one said meanwhile counts.
                let connected: Vec<_> = session.connections.keys().cloned().collect();
                for address in connected {
                    session.follow_icon(&address, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Brings a connected server's icon up to what it says of itself now.
    pub(super) fn follow_icon(&mut self, address: &str, cx: &mut Context<Self>) {
        let Some(live) = self.connection(address) else {
            return;
        };
        let Some(view) = live.now() else { return };
        let server = &view.community.server;
        let now = server.icon.as_ref().filter(|_| server.has(FEATURE));
        let (server, now) = (server.id.clone(), now.cloned());
        let connection = view.voice.connection;
        // Gone, or it was of another server that was at this address.
        if (self.icons.shown.get(address)).is_some_and(|i| now.is_none() || i.server != server) {
            self.icons.shown.remove(address);
            if let Some(b) = &self.backend {
                b.discovery.forget_server_icon(address);
            }
            cx.notify();
        }
        let Some(path) = now else {
            self.icons.asked.remove(address);
            return;
        };
        let asked = (connection, server.clone(), path.clone());
        if (self.icons.shown.get(address)).is_some_and(|i| i.path == path)
            || self.icons.fetching.contains_key(address)
            || self.icons.asked.get(address) == Some(&asked)
        {
            return;
        }
        self.icons.asked.insert(address.to_owned(), asked);
        let (command, reply) = Command::picture(ServerPicture::Icon(path.clone()));
        self.send_to(address, command);
        let address = address.to_owned();
        let at = address.clone();
        let task = cx.spawn(async move |this, cx| {
            let picture = reply.await.ok().and_then(Result::ok);
            let picture = picture.and_then(|p| pictures::image(&p));
            let _ = this.update(cx, |session, cx| {
                session.icon_came(&address, server, path, picture, cx)
            });
        });
        self.icons.fetching.insert(at, task);
    }

    /// The answer to a fetch. Without a picture the last one stays.
    fn icon_came(
        &mut self,
        address: &str,
        server: String,
        path: String,
        picture: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        self.icons.fetching.remove(address);
        if let Some(picture) = picture {
            let icon = Icon {
                server,
                path,
                picture,
            };
            self.icons.shown.insert(address.to_owned(), icon);
            cx.notify();
        }
        // It may have been replaced or removed meanwhile.
        self.follow_icon(address, cx);
    }

    /// Gives a fixture's server an icon.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_icon(&mut self, address: &str, picture: Arc<RenderImage>) {
        let path = "/api/server-icon?v=1".to_owned();
        let mut server = address.to_owned();
        if let Some(view) = self.fixture_view(address) {
            let info = &mut view.community.server;
            info.features.push(FEATURE.into());
            info.icon = Some(path.clone());
            server = info.id.clone();
        }
        let icon = Icon {
            server,
            path,
            picture,
        };
        self.icons.shown.insert(address.to_owned(), icon);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::fixtures::{self, COMMS, CUP, HOME};
    use super::*;
    use gpui::{Entity, TestAppContext};

    fn dot() -> Arc<RenderImage> {
        crate::video_frame(1, 1, vec![0, 0, 0, 255]).unwrap()
    }

    fn v(n: u32) -> String {
        format!("/api/server-icon?v={n}")
    }

    /// What a server says of its icon, as each view from the core has it.
    fn says(
        s: &Entity<VoiceSession>,
        address: &str,
        feature: bool,
        icon: Option<String>,
        cx: &mut TestAppContext,
    ) {
        s.update(cx, |s, cx| {
            let mut view = s.fixture_view(address).unwrap().clone();
            let info = &mut view.community.server;
            info.features.retain(|f| f != FEATURE);
            if feature {
                info.features.push(FEATURE.into());
            }
            info.icon = icon;
            s.apply(address, Some(Update::Ready(view)), cx);
        });
    }

    fn fetches(s: &Entity<VoiceSession>, address: &str, cx: &mut TestAppContext) -> usize {
        s.read_with(cx, |s, _| {
            let sent = s.connection(address).map(|l| l.sent.borrow().clone());
            (sent.unwrap_or_default().iter())
                .filter(|k| **k == "picture")
                .count()
        })
    }

    #[gpui::test]
    fn an_icon_is_fetched_once_and_again_when_it_changes(cx: &mut TestAppContext) {
        cx.update(crate::ui::init);
        let s = cx.update(|cx| fixtures::session("rail", cx));
        let shown = |cx: &mut TestAppContext, a: &str| s.read_with(cx, |s, _| s.icon_of(a));
        // A server without the feature isn't asked, whatever it says.
        says(&s, CUP, false, Some(v(1)), cx);
        assert_eq!(fetches(&s, CUP, cx), 0);
        says(&s, CUP, true, Some(v(1)), cx);
        says(&s, CUP, true, Some(v(1)), cx);
        assert_eq!(fetches(&s, CUP, cx), 1);
        assert_eq!(fetches(&s, COMMS, cx), 0);
        // It didn't come: its initials stay, and it isn't asked for over and
        // over.
        cx.run_until_parked();
        assert!(shown(cx, CUP).is_none());
        says(&s, CUP, true, Some(v(1)), cx);
        assert_eq!(fetches(&s, CUP, cx), 1);
        // It came: only this server's.
        let came = |n: u32, cx: &mut TestAppContext| {
            let picture = dot();
            s.update(cx, |s, cx| {
                s.icon_came(CUP, CUP.into(), v(n), Some(picture.clone()), cx)
            });
            picture
        };
        let first = came(1, cx);
        assert!(Arc::ptr_eq(&shown(cx, CUP).unwrap(), &first));
        assert!(shown(cx, COMMS).is_none());
        says(&s, CUP, true, Some(v(1)), cx);
        assert_eq!(fetches(&s, CUP, cx), 1);
        // Another was uploaded: the last one shows until it is here.
        says(&s, CUP, true, Some(v(2)), cx);
        assert_eq!(fetches(&s, CUP, cx), 2);
        assert!(Arc::ptr_eq(&shown(cx, CUP).unwrap(), &first));
        let second = came(2, cx);
        assert!(Arc::ptr_eq(&shown(cx, CUP).unwrap(), &second));
        // Removed.
        says(&s, CUP, true, None, cx);
        assert!(shown(cx, CUP).is_none());
        // One that comes after that isn't shown.
        came(2, cx);
        assert!(shown(cx, CUP).is_none());
    }

    #[gpui::test]
    fn an_icon_is_shown_while_its_server_isnt_connected_and_goes_with_its_bookmark(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::ui::init);
        let s = cx.update(|cx| fixtures::session("rail", cx));
        s.update(cx, |s, cx| {
            s.fixture_icon(HOME, dot());
            s.fixture_icon(CUP, dot());
            // Not connected: nothing is asked of it.
            s.follow_icon(HOME, cx);
            assert!(s.icon_of(HOME).is_some());
            let lost = Error::Kicked("x".into());
            s.apply(CUP, Some(Update::Ended(lost)), cx);
            assert!(s.icon_of(CUP).is_some());
            let left = s.saved.iter().filter(|a| a.address != CUP).cloned();
            s.adopt_saved(left.collect());
            assert!(s.icon_of(CUP).is_none() && s.icon_of(HOME).is_some());
        });
    }

    #[gpui::test]
    fn another_server_at_the_address_doesnt_show_the_last_ones_icon(cx: &mut TestAppContext) {
        cx.update(crate::ui::init);
        let s = cx.update(|cx| fixtures::session("rail", cx));
        s.update(cx, |s, cx| {
            s.fixture_icon(CUP, dot());
            let mut view = s.fixture_view(CUP).unwrap().clone();
            // It numbers its first icon the same.
            view.community.server.id = "another".into();
            s.apply(CUP, Some(Update::Ready(view)), cx);
            assert!(s.icon_of(CUP).is_none());
        });
        assert_eq!(fetches(&s, CUP, cx), 1);
    }
}
