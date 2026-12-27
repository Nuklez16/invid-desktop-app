//! Invite links opened from outside the app or pasted into it: the newest one
//! waits for the person to be signed in, is looked up, and joins its server
//! only once they agree. Any page or program can open one, so from outside
//! the app nothing is connected to before the person says so. One to a
//! server that is saved here already opens that server, as its bookmark does.
use super::{Saved, SessionEvent, VoiceSession, discovery_error, error_words, voice_error};
use crate::screens::voice::model;
use crate::ui::{Toast, toast};
use gpui::{App, AppContext, Context, Task};
use invid_core::{
    community::{OPENS_INVITES, Request, Service},
    discovery::Failure,
    invite::{JoinError, Link, Preview, is_link},
    invite_link::{LinkError, Short, is_short},
    session::Error,
    voice::Command,
};

/// What to say about a link that can't be read.
pub const BROKEN: &str = "This invite link isn't complete. Copy it again, or ask for a new one.";

const SIGNED_OUT: &str = "Sign in to Invid to connect to voice servers.";

/// Why a link didn't work, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The certificate isn't the link's, or (`trusted`) isn't the one the
    /// person trusted for this server before. There is no way past it here.
    Certificate { trusted: bool },
    /// The server said the invite is over. It is not sent again.
    Over(String),
    /// Anything else, which another try may get past.
    Other(String),
}

/// How far an opened link has come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// From outside the app: waiting for the person to have the server asked
    /// at all. Nothing has been sent anywhere.
    Offered,
    /// Asking the server for its name.
    Checking,
    /// Waiting for the person to join or not.
    Ready(Preview),
    Joining(Preview),
    Refused(Option<Preview>, Refused),
}

/// The link the join dialog is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub link: Link,
    pub step: Step,
}

impl Opened {
    pub fn preview(&self) -> Option<&Preview> {
        match &self.step {
            Step::Ready(p) | Step::Joining(p) => Some(p),
            Step::Refused(p, _) => p.as_ref(),
            Step::Offered | Step::Checking => None,
        }
    }

    pub fn joining(&self) -> bool {
        matches!(self.step, Step::Joining(_))
    }
}

struct Waiting {
    link: Link,
    /// The person pasted it: that they want its server asked is clear.
    pasted: bool,
}

/// What to say when the website gives no link for a pasted short one.
fn not_found(why: LinkError) -> &'static str {
    match why {
        LinkError::Gone => {
            "This invite link doesn't work. It may have ended or been revoked, or part of it is missing. Ask for a new one."
        }
        LinkError::Busy => {
            "Too many invite links were opened from this network. Try again in a while."
        }
        LinkError::Unavailable => {
            "Unable to reach Invid.au to look up this link. Try again, or ask for a direct link."
        }
    }
}

/// A pasted short link: the website is asked what it stands for, and no
/// voice server anything yet.
pub struct Finding {
    short: Short,
    /// Why there is nothing to open.
    pub error: Option<LinkError>,
}

impl Finding {
    pub fn words(&self) -> Option<&'static str> {
        self.error.map(not_found)
    }
}

#[derive(Default)]
pub(super) struct Links {
    /// Takes the place of the dialog while it is there.
    finding: Option<Finding>,
    /// Looks it up; dropping it stops that.
    find: Option<Task<()>>,
    /// Opened while signed out or while joining another one.
    waiting: Option<Waiting>,
    opened: Option<Opened>,
    /// Looks the open one up; dropping it stops that.
    check: Option<Task<()>>,
    /// The connected server asked where an invite leads, and the number of
    /// that question (`Request::OpenInvite`).
    asked: Option<(String, u64)>,
    questions: u64,
}

impl Links {
    /// A Connection that is lost answers nothing any more.
    pub(super) fn unasked(&mut self, address: &str) {
        self.asked.take_if(|(a, _)| a == address);
    }
}

/// A Connection opened for a link.
fn arriving(address: String) -> super::Live {
    super::Live {
        address,
        land: true,
        ..Default::default()
    }
}

impl VoiceSession {
    /// The link the join dialog shows, if any.
    pub fn opened_link(&self) -> Option<&Opened> {
        self.links.opened.as_ref()
    }

    /// The short link being looked up, if one is.
    pub fn finding_link(&self) -> Option<&Finding> {
        self.links.finding.as_ref()
    }

    /// Asks the website what a pasted short link stands for. From there it
    /// is a pasted `invid://` link.
    fn find_link(&mut self, short: Short, cx: &mut Context<Self>) {
        // The newest link is the one that counts.
        self.links.waiting = None;
        if self.links.opened.as_ref().is_some_and(|o| !o.joining()) {
            self.links.opened = None;
            self.links.check = None;
        }
        let job = (self.backend.as_ref()).map(|b| b.discovery.resolve_link(short.clone()));
        self.links.finding = Some(Finding { short, error: None });
        self.links.find = job.map(|job| {
            cx.spawn(async move |this, cx| {
                let found = job.await;
                let _ = this.update(cx, |session, cx| session.link_found(found, cx));
            })
        });
        cx.emit(SessionEvent::LinkOpened);
        cx.notify();
    }

    pub(super) fn link_found(&mut self, found: Result<Link, LinkError>, cx: &mut Context<Self>) {
        match (found, &mut self.links.finding) {
            (Ok(link), Some(_)) => self.take_link(link, true, cx),
            (Err(why), Some(finding)) => finding.error = Some(why),
            (_, None) => {}
        }
        cx.notify();
    }

    fn stop_finding(&mut self) {
        self.links.finding = None;
        self.links.find = None;
    }

    /// The short link for one of the connected server's invites, from the
    /// website, which is given the server's address and the invite for it.
    pub fn short_link(
        &self,
        link: Link,
        ends: Option<u64>,
        cx: &App,
    ) -> Task<Result<String, LinkError>> {
        #[cfg(test)]
        self.shortened.borrow_mut().push(link.address());
        match &self.backend {
            Some(backend) => {
                let job = backend.discovery.short_link(link, ends);
                cx.background_spawn(job)
            }
            #[cfg(any(test, feature = "preview"))]
            None => Task::ready(Ok("https://voice.invid.au/invite/hT7kQm4x".into())),
            #[cfg(not(any(test, feature = "preview")))]
            None => Task::ready(Err(LinkError::Unavailable)),
        }
    }

    /// Takes down the short links this app made for invites that are over.
    pub fn drop_short_links(&self, tokens: Vec<String>) {
        if let Some(backend) = &self.backend {
            backend.discovery.drop_short_links(tokens);
        }
    }

    /// Offers a link from outside the app, once the person is signed in: its
    /// server is asked only when they say so. Only the newest link is kept.
    pub fn offer_link(&mut self, link: Link, cx: &mut Context<Self>) {
        self.take_link(link, false, cx);
    }

    fn take_link(&mut self, link: Link, pasted: bool, cx: &mut Context<Self>) {
        self.stop_finding();
        self.links.waiting = Some(Waiting { link, pasted });
        self.next_link(cx);
    }

    /// Reads text pasted where an address goes: None when it isn't a link at
    /// all, else whether it was taken, or what to say about it.
    pub fn paste_link(&mut self, text: &str, cx: &mut Context<Self>) -> Option<Result<(), String>> {
        if is_short(text) {
            return Some(match Short::parse(text) {
                None => Err(BROKEN.into()),
                Some(_) if !self.bookmarks.signed_in => Err(SIGNED_OUT.into()),
                Some(short) => {
                    self.find_link(short, cx);
                    Ok(())
                }
            });
        }
        if !is_link(text) {
            return None;
        }
        Some(match Link::parse(text.trim()) {
            None => Err(BROKEN.into()),
            Some(_) if !self.bookmarks.signed_in => Err(SIGNED_OUT.into()),
            Some(link) => {
                self.take_link(link, true, cx);
                Ok(())
            }
        })
    }

    /// Shows the waiting link, unless it has to wait longer.
    pub(super) fn next_link(&mut self, cx: &mut Context<Self>) {
        if !self.bookmarks.signed_in || self.links.opened.as_ref().is_some_and(Opened::joining) {
            return;
        }
        match self.links.waiting.take() {
            // One that would take the person out of voice is asked about, too.
            Some(Waiting { link, pasted: true }) if !self.takes_voice(&link) => {
                self.follow_link(link, cx)
            }
            Some(Waiting { link, .. }) => {
                // Also ends the look-up of the one it takes the place of.
                self.links.check = None;
                self.links.opened = Some(Opened {
                    link,
                    step: Step::Offered,
                });
                cx.emit(SessionEvent::LinkOpened);
                cx.notify();
            }
            None => {}
        }
    }

    /// Signed out: an open link that isn't being joined waits again. Whoever
    /// signs in next is asked about it from the start.
    pub(super) fn links_signed_out(&mut self) {
        self.stop_finding();
        if self.links.opened.as_ref().is_some_and(|o| !o.joining()) {
            let opened = self.links.opened.take();
            self.links.check = None;
            self.links.waiting = self.links.waiting.take().or(opened.map(|o| Waiting {
                link: o.link,
                pasted: false,
            }));
        }
    }

    /// The saved server a link leads to, by its address and what its bookmark
    /// trusts: no server is asked.
    fn saved_for(&self, link: &Link) -> Option<String> {
        let known = (self.bookmarks.info.iter()).find(|b| link.leads_to(b))?;
        (self.saved.iter())
            .any(|s| s.address == known.address)
            .then(|| known.address.clone())
    }

    /// Whether a connected server says where an invite leads.
    fn opens_invites(&self, address: &str) -> bool {
        (self.connection(address).and_then(super::Live::now))
            .is_some_and(|v| v.community.server.has(OPENS_INVITES))
    }

    /// Whether following a link leads straight to a channel, on a server
    /// that is connected already, while in voice on another one.
    fn takes_voice(&self, link: &Link) -> bool {
        let Some(address) = self.saved_for(link) else {
            return false;
        };
        self.in_voice().is_some_and(|l| l.address != address) && self.opens_invites(&address)
    }

    /// The server a link's dialog is about, where it is connected already.
    fn link_connected(&self) -> Option<String> {
        let opened = self.links.opened.as_ref()?;
        match &opened.step {
            Step::Offered => (self.saved_for(&opened.link))
                .filter(|a| self.connection(a).is_some_and(super::Live::connected)),
            Step::Ready(preview) => self.connected_to(preview.server_id()),
            _ => None,
        }
    }

    /// The saved server that answered to a link, under whatever address.
    fn saved_as(&self, preview: &Preview) -> Option<String> {
        let address = preview.saved.as_ref()?;
        let id = self.bookmarks.info(address)?.server_id.as_deref()?;
        (id == preview.server_id() && self.saved.iter().any(|s| s.address == *address))
            .then(|| address.clone())
    }

    /// The name of the saved server the open link leads to, if it does.
    pub fn link_known(&self) -> Option<String> {
        let opened = self.links.opened.as_ref()?;
        let address = match &opened.step {
            Step::Offered => self.saved_for(&opened.link),
            Step::Ready(preview) => (self.saved_as(preview)).or_else(|| self.link_connected()),
            _ => None,
        }?;
        (self.saved.iter())
            .find(|s| s.address == address)
            .map(|s| s.label().to_owned())
    }

    /// Whether the open link's server, saved here, takes the person to the
    /// invite's channel. None before that server was asked anything.
    pub fn link_lands(&self) -> Option<bool> {
        if let Some(address) = self.link_connected() {
            // An older server only shows: it tells nobody but who arrives.
            return Some(self.opens_invites(&address));
        }
        let opened = self.links.opened.as_ref()?;
        opened.preview().map(|p| p.member_invites)
    }

    /// Opens the server of a link that is saved here, else asks the one the
    /// link leads to who it is.
    fn follow_link(&mut self, link: Link, cx: &mut Context<Self>) {
        match self.saved_for(&link) {
            Some(address) => self.open_saved(address, link, cx),
            None => self.check_link(link, cx),
        }
    }

    /// Opens a saved server a link leads to, as its bookmark does, and the
    /// invite's channel if the server names it. Whether the invite still works
    /// matters only for that, and if the server wants its password.
    ///
    /// One that is connected already is asked for that channel. One without
    /// `OPENS_INVITES` is only shown: it tells nobody but who arrives with
    /// the invite.
    fn open_saved(&mut self, address: String, link: Link, cx: &mut Context<Self>) {
        self.links.check = None;
        self.links.opened = None;
        self.flow = None;
        cx.emit(SessionEvent::LinkOpened);
        // One being opened in the background gives way to this.
        if (self.connection(&address)).is_some_and(|l| l.connected() || !l.background) {
            if self.opens_invites(&address) {
                self.ask_invite(address, link, cx);
            } else {
                self.already_there(&address, cx);
            }
            return;
        }
        #[cfg(test)]
        self.opens.borrow_mut().push(address.clone());
        if let Some(backend) = &self.backend {
            let feed = backend.discovery.open_saved(address.clone(), link);
            self.follow(arriving(address), Some(feed), cx);
        }
        cx.notify();
    }

    /// Shows a connected server, and asks it where the invite leads.
    fn ask_invite(&mut self, address: String, link: Link, cx: &mut Context<Self>) {
        self.view_server(&address, cx);
        self.links.questions += 1;
        let number = self.links.questions;
        self.links.asked = Some((address.clone(), number));
        let request = Request::OpenInvite(number, link);
        self.send_to(&address, Command::Community(request));
    }

    /// A new view of the server at `address`: goes where the invite asked
    /// about leads, once it says so, or tells why it doesn't.
    pub(super) fn invite_answered(&mut self, address: &str, cx: &mut Context<Self>) {
        let Some((_, number)) = (self.links.asked.as_ref()).filter(|(a, _)| a == address) else {
            return;
        };
        let answer = (self.connection(address).and_then(|l| l.view.as_ref()))
            .and_then(|v| v.community.opened_invite.clone())
            .filter(|(n, _)| n == number);
        let Some((_, answer)) = answer else {
            return;
        };
        self.links.asked = None;
        match answer {
            Ok(channel) => {
                if channel.is_none_or(|id| self.land_on(address, id, cx).is_none()) {
                    self.already_there(address, cx);
                }
            }
            Err(words) => toast::show(Toast::danger("This invite didn't open", words), cx),
        }
    }

    /// Shows the server that is open already, in place of joining it.
    fn already_there(&mut self, address: &str, cx: &mut Context<Self>) {
        self.view_server(address, cx);
        if (self.connection(address)).is_some_and(super::Live::connected) {
            toast::show(
                Toast::info(
                    "Already connected",
                    format!("You're connected to {} now.", self.name_of_server(address)),
                ),
                cx,
            );
        }
    }

    /// Asks the server a link leads to who it is: the first connection made
    /// for a link.
    fn check_link(&mut self, link: Link, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.lookups.borrow_mut().push(link.address());
        let job = self
            .backend
            .as_ref()
            .map(|b| b.discovery.preview(link.clone()));
        self.links.opened = Some(Opened {
            link,
            step: Step::Checking,
        });
        self.links.check = job.map(|job| {
            cx.spawn(async move |this, cx| {
                let found = job.await;
                let _ = this.update(cx, |session, cx| session.link_checked(found, cx));
            })
        });
        cx.emit(SessionEvent::LinkOpened);
        cx.notify();
    }

    /// What the server a link leads to answered.
    pub(super) fn link_checked(
        &mut self,
        found: Result<Preview, JoinError>,
        cx: &mut Context<Self>,
    ) {
        let step = match found {
            Ok(preview) => {
                if let Some(address) = self.connected_to(preview.server_id()) {
                    let leaves = self.in_voice().is_some_and(|l| l.address != address);
                    if leaves && self.opens_invites(&address) {
                        // Voice elsewhere is left only once they agree.
                    } else if let Some(opened) = &self.links.opened {
                        self.open_saved(address, opened.link.clone(), cx);
                        return;
                    }
                }
                // The invite may be for a voice channel: another one is only
                // left once the person agreed to it.
                if let Some(address) = self.saved_as(&preview)
                    && self.in_voice().is_none()
                    && let Some(opened) = &self.links.opened
                {
                    self.open_saved(address, opened.link.clone(), cx);
                    return;
                }
                Step::Ready(preview)
            }
            Err(error) => Step::Refused(None, self.refused(error, cx)),
        };
        if let Some(opened) = &mut self.links.opened {
            opened.step = step;
        }
        cx.notify();
    }

    /// The address of the server with this identity, while connected to it.
    fn connected_to(&self, server: &str) -> Option<String> {
        self.connections()
            .find(|l| l.now().is_some_and(|v| v.community.server.id == server))
            .map(|l| l.address.clone())
    }

    fn refused(&self, error: JoinError, cx: &App) -> Refused {
        match error {
            JoinError::Changed => Refused::Certificate {
                // A bookmark at the same address trusts the link's.
                trusted: (self.links.opened.as_ref()).is_some_and(|o| self.is_trusted(&o.link)),
            },
            JoinError::Distrusted => Refused::Certificate { trusted: true },
            JoinError::Full => {
                Refused::Other("You can keep up to 20 bookmarks. Remove one first.".into())
            }
            JoinError::Failed(failure) => Refused::Other(discovery_error(
                cx,
                match failure {
                    Failure::Protocol => "This server runs a version Invid Desktop can't use.",
                    Failure::InvalidResponse => "This isn't answering as a voice server.",
                    _ => "Unable to reach this server.",
                },
                "preview",
                failure,
            )),
        }
    }

    /// Whether a bookmark at the link's address has a certificate saved.
    fn is_trusted(&self, link: &Link) -> bool {
        let info = self.bookmarks.info(&link.address());
        info.is_some_and(|i| i.pin.is_some())
    }

    /// The channel and server voice is on now, which an invite to a voice
    /// channel of another server takes this person out of.
    pub fn link_leaves(&self) -> Option<(String, String)> {
        let live = self.in_voice()?;
        let opened = self.links.opened.as_ref()?;
        if self.saved_for(&opened.link).as_ref() == Some(&live.address)
            || self.link_connected().as_ref() == Some(&live.address)
        {
            return None;
        }
        let view = live.view.as_ref()?;
        let channel = model::find_channel(&view.channels, live.channel()?)?;
        Some((channel.name.to_owned(), self.name_of_server(&live.address)))
    }

    /// The join dialog's Continue, Join or Try again.
    pub fn join_link(&mut self, cx: &mut Context<Self>) {
        if let Some(Finding { short, .. }) = &self.links.finding {
            self.find_link(short.clone(), cx);
            return;
        }
        let Some(opened) = self.links.opened.clone() else {
            return;
        };
        let preview = match opened.step {
            Step::Ready(preview) => {
                match (self.link_connected()).or_else(|| self.saved_as(&preview)) {
                    Some(address) => {
                        self.open_saved(address, opened.link, cx);
                        return;
                    }
                    None => preview,
                }
            }
            Step::Refused(Some(preview), Refused::Other(_)) => preview,
            Step::Offered | Step::Refused(None, Refused::Other(_)) => {
                self.follow_link(opened.link, cx);
                return;
            }
            _ => return,
        };
        self.flow = None;
        let address = preview.address();
        if !self.saved.iter().any(|s| s.address == address) {
            // Its bookmark is saved once the server lets the person in.
            self.saved.push(Saved {
                name: preview.name.clone(),
                address: address.clone(),
                startup: false,
            });
        }
        let feed = (self.backend.as_ref()).map(|b| b.discovery.join(preview.clone()));
        self.follow(arriving(address), feed, cx);
        self.links.opened = Some(Opened {
            link: opened.link,
            step: Step::Joining(preview),
        });
        cx.notify();
    }

    /// The join dialog's Cancel. While joining it stops that.
    pub fn close_link(&mut self, cx: &mut Context<Self>) {
        if self.links.finding.is_some() {
            self.stop_finding();
            cx.notify();
            return;
        }
        self.links.check = None;
        let joining = self.joining_address();
        self.links.opened = None;
        if let Some(address) = joining
            && self.connection(&address).is_some_and(|l| !l.opened)
        {
            self.drop_connection(&address, cx);
            if self.bookmarks.info(&address).is_none() {
                self.saved.retain(|s| s.address != address);
            }
            self.refresh_saved();
            self.keep_up(cx);
        }
        cx.notify();
    }

    /// The address of the server a link is joining, while it is.
    pub(super) fn joining_address(&self) -> Option<String> {
        match &self.links.opened.as_ref()?.step {
            Step::Joining(preview) => Some(preview.address()),
            _ => None,
        }
    }

    /// Another connection to `address`, or none, took the place of the one
    /// being joined there.
    pub(super) fn link_replaced(&mut self, address: &str) {
        if self.joining_address().as_deref() == Some(address) {
            self.links.opened = None;
        }
    }

    /// The server at `address` let the person in.
    pub(super) fn link_joined(&mut self, address: &str, cx: &mut Context<Self>) {
        self.link_replaced(address);
        self.next_link(cx);
    }

    /// Joining failed before it connected. True when the join dialog says
    /// so, rather than the server's page.
    pub(super) fn link_failed(
        &mut self,
        address: &str,
        error: &Error,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.joining_address().as_deref() != Some(address) {
            return false;
        }
        let Some(Opened { link, step }) = self.links.opened.take() else {
            return false;
        };
        let Step::Joining(preview) = step else {
            self.links.opened = Some(Opened { link, step });
            return false;
        };
        // The bookmark that wasn't saved goes from the list.
        if preview.saved.is_none() {
            self.saved.retain(|s| s.address != preview.address());
        }
        self.refresh_saved();
        let refused = match error {
            Error::InviteInvalid(message) => Refused::Over(if message.is_empty() {
                "This invite is no longer valid.".into()
            } else {
                message.clone()
            }),
            Error::Discovery(
                Failure::Changed(_) | Failure::Untrusted(_) | Failure::Identity(_),
            )
            | Error::Identity => Refused::Certificate {
                trusted: preview.saved.is_some(),
            },
            Error::Discovery(Failure::Storage) => Refused::Other(voice_error(
                cx,
                "Cannot save to the protected profile.",
                error,
            )),
            other => Refused::Other(voice_error(cx, error_words(other), other)),
        };
        self.links.opened = Some(Opened {
            link,
            step: Step::Refused(Some(preview), refused),
        });
        self.next_link(cx);
        true
    }

    /// Goes to the channel the link leads to. None when there is none to
    /// go to; else whether it is joining voice there.
    pub(super) fn land_on_invite(&mut self, address: &str, cx: &mut Context<Self>) -> Option<bool> {
        let view = self.connection(address)?.view.as_ref()?;
        let id = view.community.invite_channel.clone()?;
        self.land_on(address, id, cx)
    }

    fn land_on(&mut self, address: &str, id: String, cx: &mut Context<Self>) -> Option<bool> {
        let live = self.connection(address)?;
        let view = live.view.as_ref()?;
        let channel = model::find_channel(&view.channels, &id)?;
        let me = view.board.standing.me;
        // Joining would take voice from this person's other device.
        let elsewhere = live.channel().is_none()
            && (view.members.iter()).any(|m| m.id == me && m.channel_id.is_some());
        let join = channel.voice
            && live.channel() != Some(id.as_str())
            && channel.allowed
            && !elsewhere
            && view.community.service == Service::Running;
        let asks = join && model::needs_password(view, &id);
        self.selected.insert(address.to_owned(), id.clone());
        if join {
            self.join_on(address, id, cx);
        }
        Some(join && !asks)
    }

    /// Saves a server that is known by its identity, for previews and tests.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_saved(&mut self, name: &str, host: &str) {
        let address = format!("{host}:9987");
        self.saved.push(super::saved(name, &address));
        self.bookmarks
            .info
            .push(invid_core::discovery::BookmarkInfo {
                name: name.into(),
                address,
                startup: false,
                pin: None,
                server_id: Some("preview".into()),
            });
    }

    /// Puts a link's dialog in a state, for previews and tests.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_link(&mut self, link: Link, step: Step) {
        self.bookmarks.signed_in = true;
        self.links.opened = Some(Opened { link, step });
    }

    /// As `fixture_link`, for a short link the website is asked about.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_finding(&mut self, error: Option<LinkError>) {
        self.bookmarks.signed_in = true;
        let short = Short::parse("voice.invid.au/invite/hT7kQm4x").expect("a short link");
        self.links.finding = Some(Finding { short, error });
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Update, saved};
    use super::*;
    use crate::screens::voice::{
        fixtures,
        scenes::{self, invite_link},
    };
    use gpui::{Entity, TestAppContext};

    fn preview(host: &str) -> Preview {
        Preview::made_up(invite_link(host), "Raiders", 3)
    }

    /// A session signed in or not, connected to Friday Night Squad.
    fn session(signed_in: bool, cx: &mut TestAppContext) -> Entity<VoiceSession> {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| scenes::session("invite-new", cx)).unwrap();
        session.update(cx, |s, _| s.bookmarks.signed_in = signed_in);
        session
    }

    impl VoiceSession {
        fn pasted(&mut self, link: Link, cx: &mut Context<Self>) {
            assert_eq!(self.paste_link(&link.url(), cx), Some(Ok(())));
        }
    }

    fn opened(s: &VoiceSession) -> Option<String> {
        s.opened_link().map(|o| o.link.host.clone())
    }

    #[gpui::test]
    fn the_newest_link_waits_for_signing_in(cx: &mut TestAppContext) {
        let session = session(false, cx);
        session.update(cx, |s, cx| {
            s.offer_link(invite_link("first"), cx);
            s.offer_link(invite_link("second"), cx);
            assert_eq!(opened(s), None);
            s.set_account(Some("ana".into()), cx);
            assert_eq!(opened(s).as_deref(), Some("second"));
            // Offered once.
            s.close_link(cx);
            s.next_link(cx);
            assert_eq!(opened(s), None);
            // Signing out puts an open one back, unless a newer one waits.
            s.pasted(invite_link("third"), cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Checking);
            s.set_account(None, cx);
            assert_eq!(opened(s), None);
            s.set_account(Some("ana".into()), cx);
            assert_eq!(opened(s).as_deref(), Some("third"));
            // It may be someone else now.
            assert_eq!(s.opened_link().unwrap().step, Step::Offered);
        });
    }

    #[gpui::test]
    fn a_link_from_outside_connects_nowhere_before_the_person_says_so(cx: &mut TestAppContext) {
        let session = session(false, cx);
        session.update(cx, |s, cx| {
            s.offer_link(invite_link("raid"), cx);
            s.set_account(Some("ana".into()), cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Offered);
            // Nor when it is turned down, or another takes its place.
            s.close_link(cx);
            s.offer_link(invite_link("raid"), cx);
            s.offer_link(invite_link("192.168.1.20"), cx);
            assert!(s.lookups.borrow().is_empty());
            assert!(s.links.check.is_none());
            // Continue asks its server, and only then can it be joined.
            s.join_link(cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Checking);
            assert_eq!(*s.lookups.borrow(), ["192.168.1.20:9987"]);
            s.link_checked(Ok(preview("192.168.1.20")), cx);
            assert!(matches!(s.opened_link().unwrap().step, Step::Ready(_)));
            // One opened now asks again.
            s.offer_link(invite_link("raid"), cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Offered);
            // One the person pasted says so by itself.
            s.pasted(invite_link("study"), cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Checking);
            assert_eq!(*s.lookups.borrow(), ["192.168.1.20:9987", "study:9987"]);
        });
    }

    #[gpui::test]
    fn joining_asks_first_and_says_what_it_leaves(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            s.pasted(invite_link("raid"), cx);
            // Nothing to join before the server answered.
            s.join_link(cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Checking);
            s.link_checked(Ok(preview("raid")), cx);
            assert_eq!(
                s.link_leaves(),
                Some(("Lobby".into(), "Friday Night Squad".into()))
            );
            let before = s.saved.len();
            s.join_link(cx);
            assert!(s.opened_link().unwrap().joining());
            // A provisional row, gone again when the server refuses.
            assert_eq!(s.saved.len(), before + 1);
            // A link opened meanwhile waits for this one.
            s.offer_link(invite_link("later"), cx);
            assert_eq!(opened(s).as_deref(), Some("raid"));
            assert!(s.link_failed("raid:9987", &Error::Full, cx));
            assert_eq!(s.saved.len(), before);
            assert_eq!(opened(s).as_deref(), Some("later"));
        });
    }

    #[gpui::test]
    fn a_dead_invite_or_another_certificate_ends_there(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            for (error, over) in [
                (Error::InviteInvalid("Over.".into()), true),
                (Error::Discovery(Failure::Changed([1; 32])), false),
            ] {
                s.pasted(invite_link("raid"), cx);
                s.link_checked(Ok(preview("raid")), cx);
                s.join_link(cx);
                assert!(s.link_failed("raid:9987", &error, cx));
                let refused = s.opened_link().unwrap().step.clone();
                assert!(match &refused {
                    Step::Refused(Some(_), Refused::Over(words)) => over && words == "Over.",
                    Step::Refused(Some(_), Refused::Certificate { trusted: false }) => !over,
                    _ => false,
                });
                // No way to send it again from here.
                s.join_link(cx);
                assert_eq!(s.opened_link().unwrap().step, refused);
            }
            // The same before joining, for a server trusted with another one.
            s.pasted(invite_link("raid"), cx);
            s.link_checked(Err(JoinError::Distrusted), cx);
            assert_eq!(
                s.opened_link().unwrap().step,
                Step::Refused(None, Refused::Certificate { trusted: true })
            );
            // Not reached: this one may be tried again.
            s.pasted(invite_link("raid"), cx);
            s.link_checked(Err(JoinError::Failed(Failure::Timeout)), cx);
            s.join_link(cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Checking);
        });
    }

    #[gpui::test]
    fn a_link_pasted_as_an_address_is_an_invite(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            assert_eq!(s.paste_link("voice.example.com", cx), None);
            s.open_connect(None, cx);
            s.submit_connect("invid://join?a=raid".into(), None, cx);
            let flow = s.flow.as_ref().unwrap();
            assert_eq!((flow.error.as_deref(), flow.busy), (Some(BROKEN), false));
            assert_eq!(opened(s), None);
            s.submit_connect(format!(" {} ", invite_link("raid").url()), None, cx);
            assert!(s.flow.is_none());
            assert_eq!(opened(s).as_deref(), Some("raid"));
            s.close_link(cx);
            s.bookmarks.signed_in = false;
            let taken = s.paste_link(&invite_link("raid").url(), cx);
            assert!(taken.unwrap().is_err());
        });
    }

    #[gpui::test]
    fn a_pasted_short_link_is_looked_up_and_then_that_invite(cx: &mut TestAppContext) {
        let session = session(true, cx);
        const SHORT: &str = " voice.invid.au/invite/hT7kQm4x ";
        session.update(cx, |s, cx| {
            s.open_connect(None, cx);
            // The main site has no invite pages: that is no link.
            assert_eq!(s.paste_link("https://invid.au/invite/hT7kQm4x", cx), None);
            s.submit_connect("https://voice.invid.au/invite/a b".into(), None, cx);
            assert_eq!(s.flow.as_ref().unwrap().error.as_deref(), Some(BROKEN));
            s.submit_connect(SHORT.into(), None, cx);
            assert!(s.flow.is_none() && s.finding_link().is_some());
            // The voice server is asked only once the site has answered.
            assert!(s.lookups.borrow().is_empty());
            s.link_found(Err(LinkError::Gone), cx);
            let words = s.finding_link().and_then(Finding::words);
            assert!(words.unwrap().starts_with("This invite link doesn't work."));
            // Try again, and then it is a pasted link like any other.
            s.join_link(cx);
            assert_eq!(s.finding_link().unwrap().error, None);
            s.link_found(Ok(invite_link("raid")), cx);
            assert!(s.finding_link().is_none());
            assert_eq!(opened(s).as_deref(), Some("raid"));
            assert_eq!(*s.lookups.borrow(), ["raid:9987"]);
            // Closed, an answer that still comes opens nothing.
            s.paste_link(SHORT, cx).unwrap().unwrap();
            assert_eq!(opened(s), None);
            s.close_link(cx);
            s.link_found(Ok(invite_link("late")), cx);
            assert_eq!(opened(s), None);
            // So does one another link took the place of.
            s.paste_link(SHORT, cx).unwrap().unwrap();
            s.offer_link(invite_link("newer"), cx);
            s.link_found(Ok(invite_link("late")), cx);
            assert_eq!(opened(s).as_deref(), Some("newer"));
            s.bookmarks.signed_in = false;
            assert!(s.paste_link(SHORT, cx).unwrap().is_err());
        });
    }

    #[gpui::test]
    fn an_invites_channel_is_where_it_lands(cx: &mut TestAppContext) {
        // (channel, selected, joined): a voice channel is joined, a text one
        // shown, and one that is gone lands as any connection does.
        for (channel, selected, joined) in [
            (Some("gaming"), Some("gaming"), Some("gaming")),
            (Some("chat"), Some("chat"), None),
            (Some("gone"), None, Some("lobby")),
            (None, None, Some("lobby")),
        ] {
            let session = session(true, cx);
            session.update(cx, |s, cx| {
                // In voice nowhere: nothing keeps it from landing.
                let first = s.live_mut().and_then(|l| l.view.as_mut()).unwrap();
                first.voice.channel = None;
                s.pasted(invite_link("raid"), cx);
                s.link_checked(Ok(preview("raid")), cx);
                s.join_link(cx);
                let mut view = fixtures::server_view();
                view.channels = vec![
                    fixtures::voice_row("lobby", "Lobby", true),
                    fixtures::voice_row("gaming", "Gaming", false),
                    invid_core::sidebar::Row::Text {
                        id: "chat".into(),
                        name: "chat".into(),
                        details: Default::default(),
                        can_send: true,
                    },
                ]
                .into();
                view.voice.channel = None;
                let mut members = (*view.members).clone();
                for m in &mut members {
                    m.channel_id = None;
                }
                view.members = members.into();
                view.community.invite_channel = channel.map(Into::into);
                s.apply("raid:9987", Some(Update::Ready(view)), cx);
                assert_eq!(s.opened_link(), None);
                assert_eq!(
                    s.selected.get("raid:9987").map(String::as_str),
                    selected,
                    "{channel:?}"
                );
                let joins: Vec<_> = s.joins.borrow().clone();
                assert_eq!(joins, Vec::from_iter(joined), "{channel:?}");
            });
        }
    }

    #[gpui::test]
    fn a_link_to_a_saved_server_opens_it_and_joins_nothing(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            s.fixture_saved("Raiders", "raid");
            let before = s.saved.len();
            // From outside, the person is still asked first, and no server is.
            s.offer_link(invite_link("raid"), cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Offered);
            assert_eq!(s.link_known().as_deref(), Some("Raiders"));
            assert!(s.opens.borrow().is_empty());
            s.join_link(cx);
            assert_eq!(*s.opens.borrow(), ["raid:9987"]);
            // Pasted, it opens at once.
            s.pasted(invite_link("raid"), cx);
            assert_eq!(*s.opens.borrow(), ["raid:9987", "raid:9987"]);
            assert_eq!(s.opened_link(), None);
            // Nobody was asked who they are, and the bookmark is the one it was.
            assert!(s.lookups.borrow().is_empty());
            assert_eq!(s.saved.len(), before);
            // A bookmark that trusts another certificate settles nothing.
            s.bookmarks.info.last_mut().unwrap().pin = Some("AA".into());
            s.pasted(invite_link("raid"), cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Checking);
            assert_eq!(s.opens.borrow().len(), 2);
        });
    }

    #[gpui::test]
    fn a_saved_server_is_known_under_another_address(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            s.fixture_saved("Raiders", "lan");
            let answer = || {
                let mut p = preview("raid");
                p.saved = Some("lan:9987".into());
                Ok(p)
            };
            // Connected elsewhere: that is left only once they agree.
            s.pasted(invite_link("raid"), cx);
            s.link_checked(answer(), cx);
            assert!(matches!(s.opened_link().unwrap().step, Step::Ready(_)));
            assert_eq!(s.link_known().as_deref(), Some("Raiders"));
            assert_eq!(s.link_lands(), Some(true));
            let mut older = answer().unwrap();
            older.member_invites = false;
            s.link_checked(Ok(older), cx);
            assert_eq!(s.link_lands(), Some(false));
            assert!(s.opens.borrow().is_empty());
            s.join_link(cx);
            assert_eq!(*s.opens.borrow(), ["lan:9987"]);
            // With nothing to leave it opens at once.
            s.connections.clear();
            s.pasted(invite_link("raid"), cx);
            s.link_checked(answer(), cx);
            assert_eq!(s.opens.borrow().len(), 2);
            assert_eq!(s.opened_link(), None);
        });
    }

    #[gpui::test]
    fn a_password_wanted_once_the_invite_is_over_keeps_the_bookmark(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            let before = s.saved.len();
            let address = s.voice_address().unwrap();
            s.live_mut().unwrap().opened = false;
            s.ended(&address, Error::InviteOver, cx);
            assert_eq!(s.saved.len(), before);
            let ended = s.ended_at(&address).unwrap();
            let asked = model::Asked::InviteOver;
            assert_eq!(ended.why, model::Ended::Password(asked));
        });
    }

    #[gpui::test]
    fn the_server_already_open_needs_no_joining(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            s.saved.push(saved("Study", "study:9987"));
            s.view_server("study:9987", cx);
            let view = s.live_mut().and_then(|l| l.view.as_mut()).unwrap();
            view.community.server.id = preview("raid").server_id().to_owned();
            s.pasted(invite_link("raid"), cx);
            s.link_checked(Ok(preview("raid")), cx);
            assert_eq!(s.opened_link(), None);
            assert!(s.here());
        });
    }
    /// "study" saved and connected as well as Friday Night Squad, where the
    /// person is in voice, on a server that says where an invite leads.
    fn on_study(cx: &mut TestAppContext, opens: bool) -> Entity<VoiceSession> {
        let session = session(true, cx);
        session.update(cx, |s, _| {
            s.fixture_saved("Study", "study");
            let mut view = fixtures::server_view();
            view.voice.channel = None;
            view.channels = vec![
                fixtures::voice_row("lobby", "Lobby", true),
                fixtures::voice_row("reading", "Reading", false),
            ]
            .into();
            view.members = Default::default();
            if opens {
                view.community.server.features.push(OPENS_INVITES.into());
            }
            let mut live = super::super::Live::fixture(Some(view), None);
            live.address = "study:9987".into();
            s.fixture_live(live);
        });
        session
    }

    fn answered(
        s: &mut VoiceSession,
        answer: Result<Option<String>, String>,
        cx: &mut Context<VoiceSession>,
    ) {
        let mut view = s.connection("study:9987").unwrap().view.clone().unwrap();
        view.community.opened_invite = Some((s.links.questions, answer));
        assert!(s.apply("study:9987", Some(Update::Ready(view)), cx));
    }

    #[gpui::test]
    fn an_invite_to_a_connected_server_leads_to_its_channel(cx: &mut TestAppContext) {
        let session = on_study(cx, true);
        session.update(cx, |s, cx| {
            // In voice on another server: asked about first, pasted or not.
            s.pasted(invite_link("study"), cx);
            assert_eq!(s.opened_link().unwrap().step, Step::Offered);
            assert_eq!(s.link_lands(), Some(true));
            assert_eq!(
                s.link_leaves(),
                Some(("Lobby".into(), "Friday Night Squad".into()))
            );
            let sent = |s: &VoiceSession| s.connection("study:9987").unwrap().sent.take();
            assert_eq!(sent(s), [""; 0]);
            s.join_link(cx);
            assert_eq!(s.opened_link(), None);
            assert_eq!(s.viewed_address(), "study:9987");
            assert_eq!(sent(s).len(), 1);
            assert!(s.joins.borrow().is_empty());
            // An answer to another question is not this one's.
            let mut view = s.connection("study:9987").unwrap().view.clone().unwrap();
            view.community.opened_invite = Some((99, Ok(Some("lobby".into()))));
            s.apply("study:9987", Some(Update::Ready(view)), cx);
            assert!(s.joins.borrow().is_empty());
            answered(s, Ok(Some("reading".into())), cx);
            assert_eq!(*s.joins.borrow(), ["reading"]);
            assert_eq!(s.selected.get("study:9987").unwrap(), "reading");
            // Once only.
            answered(s, Ok(Some("reading".into())), cx);
            assert_eq!(s.joins.borrow().len(), 1);
            // Found by its identity, under another address: the same.
            s.joins.borrow_mut().clear();
            let id = preview("raid").server_id().to_owned();
            s.fixture_view("study:9987").unwrap().community.server.id = id;
            s.pasted(invite_link("raid"), cx);
            s.link_checked(Ok(preview("raid")), cx);
            assert!(matches!(s.opened_link().unwrap().step, Step::Ready(_)));
            assert_eq!(s.link_known().as_deref(), Some("Study"));
            s.join_link(cx);
            answered(s, Ok(Some("lobby".into())), cx);
            assert_eq!(*s.joins.borrow(), ["lobby"]);
            assert!(!s.saved.iter().any(|s| s.address == "raid:9987"));
        });
    }

    #[gpui::test]
    fn an_invite_without_a_channel_or_that_is_over_joins_nothing(cx: &mut TestAppContext) {
        let session = on_study(cx, true);
        session.update(cx, |s, cx| {
            // In voice nowhere: a pasted one asks nobody.
            let first = s.live_mut().and_then(|l| l.view.as_mut()).unwrap();
            first.voice.channel = None;
            for answer in [
                Ok(None),
                Ok(Some("gone".into())),
                Err("This invite is no longer valid.".to_owned()),
            ] {
                s.pasted(invite_link("study"), cx);
                assert_eq!(s.opened_link(), None);
                assert!(s.links.asked.is_some());
                answered(s, answer.clone(), cx);
                assert!(s.links.asked.is_none() && s.joins.borrow().is_empty());
                let shown = toast::showing(cx).unwrap();
                match answer {
                    Err(words) => assert_eq!(shown.message, words),
                    Ok(_) => assert_eq!(shown.title, "Already connected"),
                }
            }
            // A connection that is lost has nothing to answer.
            s.pasted(invite_link("study"), cx);
            s.apply("study:9987", Some(Update::Reconnecting(1)), cx);
            assert!(s.links.asked.is_none());
        });
    }

    #[gpui::test]
    fn an_older_server_is_only_shown(cx: &mut TestAppContext) {
        let session = on_study(cx, false);
        session.update(cx, |s, cx| {
            s.pasted(invite_link("study"), cx);
            assert_eq!(s.opened_link(), None);
            assert_eq!(s.viewed_address(), "study:9987");
            assert!(s.links.asked.is_none() && s.joins.borrow().is_empty());
            assert!(s.connection("study:9987").unwrap().sent.borrow().is_empty());
        });
    }

    #[gpui::test]
    fn a_link_to_the_open_server_leaves_nothing(cx: &mut TestAppContext) {
        let session = session(true, cx);
        session.update(cx, |s, cx| {
            s.fixture_saved("Raiders", "raid");
            s.offer_link(invite_link("raid"), cx);
            assert_eq!(
                s.link_leaves(),
                Some(("Lobby".into(), "Friday Night Squad".into()))
            );
            // What that server can do isn't known yet.
            assert_eq!(s.link_lands(), None);
            let first = s.saved[0].address.clone();
            let mut live = s.connections.remove(&first).unwrap();
            live.address = "raid:9987".into();
            s.fixture_live(live);
            assert_eq!(s.link_lands(), Some(false));
            assert_eq!(s.link_known().as_deref(), Some("Raiders"));
            assert_eq!(s.link_leaves(), None);
        });
    }
}
