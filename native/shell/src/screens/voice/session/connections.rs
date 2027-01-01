//! The app's Connections, one per server: which are kept, which one is on
//! screen and which one has voice, and what reaches which.
//!
//! Two families of accessors, never to be mixed up:
//! - the *viewed* server (`viewed*`, `connected_view`, `phase`, `shown`,
//!   `rows`): the sidebar, chat, panels, menus and dialogs;
//! - the *voice* server (`in_voice`, `voice_*`): the voice bar, hotkeys,
//!   push to talk, whispers, the overlay, the tray, shares, Watch together
//!   and recording.
use super::*;

/// One Connection: open, being opened or being won back.
#[derive(Default)]
pub struct Live {
    /// Its bookmark's address, as saved; what it is found by.
    pub address: String,
    /// None once connected.
    pub phase: Option<Phase>,
    /// The latest view; kept while reconnecting for the server's name.
    pub view: Option<View>,
    pub remote: Option<Remote>,
    /// It was connected at least once: a later failure ends on its page,
    /// an earlier one goes back to the connect dialog.
    pub opened: bool,
    /// Join the default channel once connected (a person's fresh connect).
    pub land: bool,
    /// The voice channel to join once connected, in place of that one.
    pub go_to: Option<String>,
    /// Going back where the app closed, on launch: a failure is told as a
    /// toast, since the person may be anywhere in the app.
    pub launch: bool,
    /// Opened only to stay connected: it comes and goes without a sound or
    /// a word. No longer once the person joins voice there.
    pub background: bool,
    /// To be closed once voice leaves it: "Stay connected" was turned off,
    /// or another device removed its bookmark, while in voice there.
    pub(super) closes: bool,
    pub(super) generation: u64,
    pub(super) task: Option<Task<()>>,
    pub(super) reports: Option<Reports>,
    /// The last alert, request results (server, moderation) and poke told.
    pub(super) last_alert: Seen,
    pub(super) results: (Seen, Seen),
    pub(super) pokes: Seen,
    /// The last "Not back in voice" told.
    pub(super) not_back: u64,
    /// The last "Can't whisper" told.
    pub(in crate::screens::voice) not_whispered: u64,
    /// The last password refusal that opened the prompt.
    pub(super) password_asks: u64,
    /// The password it was opened with, and whether to save it once the
    /// server took it. Never shown or logged.
    pub(super) typed: Option<(Zeroizing<String>, bool)>,
    /// The old device to remove once a key reset has connected again.
    pub(super) pending_removal: Option<String>,
    /// What decides the sounds for its changes.
    pub(in crate::screens::voice) sequence: super::super::sounds::Sequence,
    /// The number of the webhook request whose address a page waits for.
    pub(super) awaits_address: Option<u64>,
    /// The bots were asked for on this connection, for who made them.
    pub(super) listed_bots: bool,
    /// The number of the bot request whose token a page waits for.
    pub(super) awaits_token: Option<u64>,
    /// What was sent to it, for tests.
    #[cfg(test)]
    pub sent: std::cell::RefCell<Vec<&'static str>>,
    /// The requests among it, whole.
    #[cfg(test)]
    pub requests: std::cell::RefCell<Vec<Request>>,
    /// The commands asked of bots among it, whole.
    #[cfg(test)]
    pub invoked: std::cell::RefCell<Vec<(invid_core::text::Post, invid_core::command::Invocation)>>,
    /// Refuses what is sent, as a connection with a full queue does.
    #[cfg(test)]
    pub full: std::cell::Cell<bool>,
}

impl Live {
    /// One that was open, for previews and tests.
    pub fn fixture(view: Option<View>, phase: Option<Phase>) -> Self {
        Self {
            phase,
            view,
            opened: true,
            ..Default::default()
        }
    }

    pub fn connected(&self) -> bool {
        self.phase.is_none() && self.view.is_some()
    }

    /// The view while connected.
    pub fn now(&self) -> Option<&View> {
        self.view.as_ref().filter(|_| self.phase.is_none())
    }

    /// The voice channel this person is in there, or is going back to.
    pub fn channel(&self) -> Option<&str> {
        self.view.as_ref()?.voice.channel.as_deref()
    }

    /// The phase, with the reconnect details filled in from the core.
    pub fn phase_now(&self) -> Option<Phase> {
        match self.phase.clone()? {
            Phase::Reconnecting(mut r) => {
                if let Some(remote) = &self.remote {
                    r.trying = remote.next_retry().is_none();
                    r.restarting = remote.restarting();
                    r.offline = remote.offline();
                }
                Some(Phase::Reconnecting(r))
            }
            p => Some(p),
        }
    }

    /// Whether the connection will see it: not when its queue is full.
    pub(super) fn send(&self, command: Command) -> bool {
        #[cfg(test)]
        {
            if self.full.get() {
                return false;
            }
            self.sent.borrow_mut().push(kind(&command));
            if let Command::Community(request) = &command {
                self.requests.borrow_mut().push(request.clone());
            }
            if let Command::Invoke(post, command) = &command {
                (self.invoked.borrow_mut()).push((post.clone(), command.clone()));
            }
        }
        (self.remote.as_ref()).is_none_or(|remote| remote.try_voice(command))
    }

    /// Asks once for who made the bots here, for their cards, when this
    /// person may know.
    pub(super) fn list_bots(&mut self) {
        let Some(view) = self.view.as_ref().filter(|_| !self.listed_bots) else {
            return;
        };
        let bot = |kind| kind == invid_core::text::AuthorKind::Bot;
        let any = view.members.iter().any(|m| bot(m.kind))
            || (view.community.known.iter().flatten()).any(|k| bot(k.kind));
        if any && view.community.bots.is_none() && super::super::bots::may_manage(view) {
            // Asked again later when the connection couldn't take it.
            self.listed_bots = self.send(Command::Community(Request::ListBots));
        }
    }

    /// Drops a webhook's address or a bot's token nobody waits for from the
    /// view, and has the connection drop it too.
    pub(super) fn forget_unwanted_secrets(&mut self) {
        let (address, token) = (self.awaits_address, self.awaits_token);
        let Some(view) = &mut self.view else {
            return;
        };
        let hook = (view.community.made_webhook).take_if(|(number, _)| Some(*number) != address);
        let bot = (view.community.made_bot).take_if(|(number, _)| Some(*number) != token);
        if let Some((number, _)) = hook {
            self.send(Command::Community(Request::ForgetWebhook(number)));
        }
        if let Some((number, _)) = bot {
            self.send(Command::Community(Request::ForgetBotToken(number)));
        }
    }

    fn mentions(&self) -> usize {
        (self.now()).map_or(0, |v| v.text.badges.values().map(|b| b.mentions).sum())
    }

    /// Whether a channel the person would see marked in the sidebar has
    /// something unread: not one they muted, nor any of a muted server.
    fn unread(&self) -> bool {
        self.now().is_some_and(|v| {
            (v.channels.iter().filter_map(model::channel)).any(|c| {
                (v.text.badges.get(c.id)).is_some_and(|b| b.unread > 0 || b.mentions > 0)
                    && !v.community.notify.muted_in(c.id)
            })
        })
    }
}

/// Why a server's Connection ended for good, until the person opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndedAt {
    pub name: String,
    pub address: String,
    pub why: Ended,
    /// It was only kept in the background: its page says why it isn't
    /// connected, and nothing else does.
    pub quiet: bool,
    /// This person was in voice there.
    pub voice: bool,
}

/// How a server's Connection is, in a word: its dot in the server rail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServerState {
    /// Not connected, and nothing is wrong.
    #[default]
    Off,
    Connected,
    /// Connecting or reconnecting.
    Waiting,
    /// Waiting for the computer to come back online.
    Offline,
    /// It needs something only the person can give (its password, a look at
    /// its Fingerprint).
    Needs,
    /// It ended: reconnecting gave up, or the person was removed.
    Lost,
}

/// What one server has to tell at a glance (`VoiceSession::server_signal`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerSignal {
    pub state: ServerState,
    /// Unread mentions of this person: the only thing counted in red.
    pub mentions: usize,
    /// Something is unread in a channel that isn't muted, a mention or not:
    /// a quiet dot, never a number and never a notification.
    pub unread: bool,
    /// This person is in voice there.
    pub voice: bool,
}

/// Which Connection a command is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Viewed,
    Voice,
    All,
}

/// Every command is here by name, so that a new one has to be placed.
fn scope(command: &Command) -> Scope {
    match command {
        // What this device does in the voice channel it is in.
        Command::Leave
        | Command::Record(_)
        | Command::Together(_)
        | Command::ShareSources
        | Command::StartShare(_)
        | Command::StopShare
        | Command::Watch { .. }
        | Command::Preview(_)
        | Command::Tile { .. }
        | Command::Whispers(_)
        | Command::Meter(_) => Scope::Voice,
        // What is about the person or this computer, whatever the server.
        Command::Audio(_)
        | Command::State { .. }
        | Command::Devices(_)
        | Command::Away(..)
        | Command::Community(
            Request::Status(_) | Request::AwayMessage(_) | Request::DeveloperStats(_),
        ) => Scope::All,
        Command::ManageChannels { .. }
        | Command::WatchFiles(_)
        | Command::ChannelFileNames { .. }
        | Command::ChannelFileTransfer { .. }
        | Command::Reorder(..)
        | Command::Activity
        | Command::Join(..)
        | Command::OpenText(_)
        | Command::WriteText(..)
        | Command::Attach(..)
        | Command::SaveAttachment(..)
        | Command::Search(_)
        | Command::StopSearch
        | Command::ClearSearch
        | Command::Notify(_)
        | Command::Picture(..)
        | Command::ServerIcon(..)
        | Command::Media(..)
        | Command::ActText(..)
        | Command::Asked(_)
        | Command::Poll(..)
        | Command::SendVoice(..)
        | Command::Post(_)
        | Command::Invoke(..)
        | Command::OlderText(_)
        | Command::ShowText(_)
        | Command::TextPins(..)
        | Command::Threads(..)
        | Command::MarkRead(..)
        | Command::MarkChannelRead(_)
        | Command::RemovePreview { .. }
        | Command::SendText { .. }
        | Command::Moderate { .. }
        | Command::Community(_) => Scope::Viewed,
    }
}

/// Another of a command that goes to every Connection (`Scope::All`).
fn copy(command: &Command) -> Option<Command> {
    Some(match command {
        Command::Audio(audio) => Command::Audio(audio.clone()),
        Command::State { muted, deafened } => Command::State {
            muted: *muted,
            deafened: *deafened,
        },
        Command::Devices(list) => Command::Devices(list.clone()),
        Command::Away(status, mute) => Command::Away(*status, *mute),
        Command::Community(request) => Command::Community(request.clone()),
        _ => return None,
    })
}

#[cfg(test)]
fn kind(command: &Command) -> &'static str {
    match command {
        Command::Audio(_) => "audio",
        Command::State { .. } => "state",
        Command::Devices(_) => "devices",
        Command::Away(..) => "away",
        Command::Whispers(_) => "whispers",
        Command::Community(Request::Status(_)) => "status",
        Command::Community(Request::AwayMessage(_)) => "away message",
        Command::Community(Request::UpdateServer(_)) => "server update",
        Command::Community(Request::ListBans) => "list bans",
        Command::Community(Request::ListInvites) => "list invites",
        Command::Community(Request::ListWebhooks) => "list webhooks",
        Command::Community(Request::CreateWebhook { .. }) => "create webhook",
        Command::Community(Request::UpdateWebhook { .. }) => "update webhook",
        Command::Community(Request::RegenerateWebhook { .. }) => "regenerate webhook",
        Command::Community(Request::DeleteWebhook(_)) => "delete webhook",
        Command::Community(Request::ForgetWebhook(_)) => "forget webhook",
        Command::Community(Request::ListBots) => "list bots",
        Command::Community(Request::CreateBot { .. }) => "create bot",
        Command::Community(Request::UpdateBot { .. }) => "update bot",
        Command::Community(Request::RegenerateBot { .. }) => "regenerate bot",
        Command::Community(Request::DeleteBot(_)) => "delete bot",
        Command::Community(Request::ForgetBotToken(_)) => "forget bot token",
        Command::Community(Request::RemoveDevice(_)) => "remove device",
        Command::Invoke(..) => "invoke",
        Command::Join(..) => "join",
        Command::Leave => "leave",
        Command::Post(_) => "post",
        Command::OpenText(_) => "open text",
        Command::Together(_) => "together",
        Command::Watch { .. } => "watch",
        Command::Tile { .. } => "tile",
        Command::StopShare => "stop share",
        Command::MarkChannelRead(_) => "mark read",
        Command::Notify(_) => "notify",
        Command::Picture(..) => "picture",
        Command::ServerIcon(..) => "server icon",
        Command::ClearSearch => "clear search",
        Command::WatchFiles(_) => "files",
        _ => "other",
    }
}

impl VoiceSession {
    // ---- Every server ------------------------------------------------------

    /// The Connection to a server, open or not yet.
    pub fn connection(&self, address: &str) -> Option<&Live> {
        self.connections.get(address)
    }

    pub(in crate::screens::voice) fn live_at(&mut self, address: &str) -> Option<&mut Live> {
        self.connections.get_mut(address)
    }

    /// Every Connection, in the order servers are saved.
    pub fn connections(&self) -> impl Iterator<Item = &Live> {
        self.saved
            .iter()
            .filter_map(|s| self.connections.get(&s.address))
    }

    /// Why a server's Connection ended, until it is opened again.
    pub fn ended_at(&self, address: &str) -> Option<&EndedAt> {
        self.ended.get(address)
    }

    /// A server's name as the person knows it: its own name once connected,
    /// else the saved one (`serverLabel`).
    pub fn name_of_server(&self, address: &str) -> String {
        if let Some(v) = self.connection(address).and_then(|l| l.view.as_ref())
            && !v.community.server.name.is_empty()
        {
            return v.community.server.name.clone();
        }
        if let Some(e) = self.ended_at(address).filter(|e| !e.name.is_empty()) {
            return e.name.clone();
        }
        self.saved
            .iter()
            .find(|s| s.address == address)
            .map_or_else(|| address.to_owned(), |s| s.label().to_owned())
    }

    /// What a server has to tell at a glance.
    pub fn server_signal(&self, address: &str) -> ServerSignal {
        let Some(live) = self.connection(address) else {
            let state = match self.ended_at(address).map(|e| &e.why) {
                None => ServerState::Off,
                Some(Ended::Password(_) | Ended::Certificate(_) | Ended::Untrusted(_))
                | Some(Ended::Identity | Ended::DeviceKeys(_)) => ServerState::Needs,
                Some(_) => ServerState::Lost,
            };
            return ServerSignal {
                state,
                ..Default::default()
            };
        };
        ServerSignal {
            state: match live.phase_now() {
                Some(Phase::Reconnecting(r)) if r.offline => ServerState::Offline,
                Some(_) => ServerState::Waiting,
                None => ServerState::Connected,
            },
            mentions: live.mentions(),
            unread: live.unread(),
            voice: self.in_voice().is_some_and(|l| l.address == address),
        }
    }

    /// Whether a bookmark stays connected.
    pub fn stays(&self, address: &str) -> bool {
        self.bookmarks.layout.stays(address)
    }

    // ---- The server on screen ----------------------------------------------

    /// The server on screen, by its place in `saved`: the one chosen, else
    /// the one with voice, else one the person opened, else the first.
    pub fn viewed(&self) -> Option<usize> {
        let at = |address: &str| self.saved.iter().position(|s| s.address == address);
        self.viewed
            .as_deref()
            .and_then(at)
            .or_else(|| at(&self.in_voice()?.address))
            .or_else(|| at(&self.connections().find(|l| !l.background)?.address))
            .or_else(|| {
                (self.saved.iter())
                    .position(|s| self.ended_at(&s.address).is_some_and(|e| !e.quiet))
            })
            .or((!self.saved.is_empty()).then_some(0))
    }

    /// The address of the server on screen; empty without one.
    pub fn viewed_address(&self) -> String {
        self.viewed()
            .and_then(|i| self.saved.get(i))
            .map(|s| s.address.clone())
            .unwrap_or_default()
    }

    /// The Connection to the server on screen, open or not yet.
    pub fn viewed_live(&self) -> Option<&Live> {
        self.connections
            .get(&self.saved.get(self.viewed()?)?.address)
    }

    /// Whether the server on screen has a Connection, open or not yet.
    pub fn here(&self) -> bool {
        self.viewed_live().is_some()
    }

    /// Why the Connection to the server on screen ended.
    pub fn ended_here(&self) -> Option<&EndedAt> {
        self.ended_at(&self.viewed_address())
            .filter(|_| !self.here())
    }

    /// The view of the server on screen while connected to it.
    pub fn connected_view(&self) -> Option<&View> {
        self.viewed_live()?.now()
    }

    /// The name of the server on screen.
    pub fn viewed_name(&self) -> String {
        self.name_of_server(&self.viewed_address())
    }

    /// The phase of the Connection on screen.
    pub fn phase(&self) -> Option<Phase> {
        self.viewed_live()?.phase_now()
    }

    /// When the next reconnect attempt to the server on screen is due.
    pub fn next_retry(&self) -> Option<Instant> {
        self.retry_of(self.viewed_live())
    }

    fn retry_of(&self, live: Option<&Live>) -> Option<Instant> {
        if let (Some(at), Some(wait)) = (self.frozen, self.fixture_retry) {
            return Some(at + wait);
        }
        live?.remote.as_ref()?.next_retry()
    }

    // ---- The server with voice ---------------------------------------------

    /// The Connection this person is in voice on, or going back to voice on.
    /// At most one: while voice moves, the one it goes to.
    pub fn in_voice(&self) -> Option<&Live> {
        let sits = |l: &&Live| l.channel().is_some();
        (self.voice.as_deref())
            .and_then(|a| self.connection(a))
            .filter(sits)
            .or_else(|| self.connections().find(sits))
    }

    /// The Connection the voice bar, the hotkeys and the overlay act on: the
    /// one with voice, else the one joining, else the one on screen, else
    /// any that is connected.
    pub fn voice_live(&self) -> Option<&Live> {
        let going = |l: &&Live| (l.now()).is_some_and(|v| v.voice.joining || v.voice.back.pending);
        self.in_voice()
            .or_else(|| self.connections().find(going))
            .or_else(|| self.viewed_live())
            .or_else(|| self.connections().find(|l| l.connected()))
            .or_else(|| self.connections().find(|l| !l.background))
    }

    /// The Connection this person was in voice on when winning it back was
    /// given up, or that was the only one, until they see to it or join
    /// voice elsewhere.
    pub fn voice_lost(&self) -> Option<&EndedAt> {
        if self.in_voice().is_some() {
            return None;
        }
        let alone = self.voice_live().is_none();
        (self.saved.iter())
            .filter_map(|s| self.ended_at(&s.address))
            .find(|e| matches!(e.why, Ended::GaveUp(_)) && (e.voice || (alone && !e.quiet)))
    }

    /// The view of the server voice acts on, while connected to it.
    pub fn voice_view(&self) -> Option<&View> {
        self.voice_live()?.now()
    }

    /// The name of the server voice acts on.
    pub fn voice_name(&self) -> String {
        self.voice_live()
            .map(|l| self.name_of_server(&l.address))
            .unwrap_or_default()
    }

    /// The address of the server voice acts on.
    pub fn voice_address(&self) -> Option<String> {
        self.voice_live().map(|l| l.address.clone())
    }

    /// The phase of the server voice acts on.
    pub fn voice_phase(&self) -> Option<Phase> {
        self.voice_live()?.phase_now()
    }

    /// Whether the server on screen is the one voice acts on.
    pub fn voice_here(&self) -> bool {
        self.voice_live()
            .is_some_and(|l| l.address == self.viewed_address())
    }

    /// The channel and the server joining voice on the server on screen
    /// takes this person out of; None when voice is there or nowhere.
    pub fn voice_elsewhere(&self) -> Option<(String, String)> {
        let live = self.in_voice()?;
        if live.address == self.viewed_address() {
            return None;
        }
        let view = live.view.as_ref()?;
        let channel = model::find_channel(&view.channels, live.channel()?)
            .map_or_else(|| "your channel".to_owned(), |c| c.name.to_owned());
        Some((channel, self.name_of_server(&live.address)))
    }

    /// Said where a voice channel of the server on screen is joined, while
    /// in voice on another.
    pub fn leaves_words(&self) -> Option<String> {
        let (channel, server) = self.voice_elsewhere()?;
        Some(format!("You'll leave {channel} on {server}."))
    }

    /// Shows the server voice acts on and the channel the person is in.
    pub fn show_voice(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.voice_live() else {
            return;
        };
        let address = live.address.clone();
        if let Some(channel) = live.channel() {
            self.selected.insert(address.clone(), channel.to_owned());
        }
        self.viewed = Some(address);
        self.settle_voice(cx);
        cx.notify();
    }

    // ---- Sending -----------------------------------------------------------

    /// Sends a command to the Connection it is for (`scope`): the server on
    /// screen, the one with voice, or all of them.
    pub fn send(&self, command: Command) {
        #[cfg(test)]
        self.record(&command);
        let live = match scope(&command) {
            Scope::Viewed => self.viewed_live(),
            Scope::Voice => self.voice_live(),
            Scope::All => {
                for live in self.connections() {
                    if let Some(command) = copy(&command) {
                        live.send(command);
                    }
                }
                return;
            }
        };
        if let Some(live) = live {
            live.send(command);
        }
    }

    /// Sends a command to one server, whatever is on screen.
    pub fn send_to(&self, address: &str, command: Command) {
        #[cfg(test)]
        self.record(&command);
        if let Some(live) = self.connection(address) {
            live.send(command);
        }
    }

    pub fn request(&self, request: Request) {
        self.send(Command::Community(request));
    }

    /// Sends a numbered webhook request to the server at `address`, and gives
    /// its number; None when it couldn't be sent. `makes_address`: its answer
    /// has an address, to be fetched with `take_webhook`.
    pub(in crate::screens::voice) fn ask_webhook(
        &mut self,
        address: &str,
        makes_address: bool,
        request: impl FnOnce(u64) -> Request,
    ) -> Option<u64> {
        self.webhook_requests += 1;
        let number = self.webhook_requests;
        let live = self.connections.get_mut(address)?;
        if live.phase.is_some() || !live.send(Command::Community(request(number))) {
            return None;
        }
        if makes_address {
            live.awaits_address = Some(number);
        }
        Some(number)
    }

    /// The webhook the request of this number made, with its address, which
    /// is then kept nowhere else.
    pub(in crate::screens::voice) fn take_webhook(
        &mut self,
        address: &str,
        number: u64,
    ) -> Option<invid_core::webhook::Made> {
        let live = self.connections.get_mut(address)?;
        live.awaits_address = live.awaits_address.filter(|n| *n != number);
        let (_, made) =
            (live.view.as_mut()?.community.made_webhook).take_if(|(n, _)| *n == number)?;
        live.send(Command::Community(Request::ForgetWebhook(number)));
        Some(made)
    }

    /// Nobody waits for a webhook's address from this server any more.
    pub(in crate::screens::voice) fn forget_webhook(&mut self, address: &str) {
        let Some(live) = self.connections.get_mut(address) else {
            return;
        };
        if let Some(number) = live.awaits_address.take() {
            live.send(Command::Community(Request::ForgetWebhook(number)));
        }
        if let Some(view) = &mut live.view {
            view.community.made_webhook = None;
        }
    }

    /// Sends a numbered bot request to the server at `address`, and gives its
    /// number; None when it couldn't be sent. `makes_token`: its answer has a
    /// token, to be fetched with `take_token`.
    pub(in crate::screens::voice) fn ask_bot(
        &mut self,
        address: &str,
        makes_token: bool,
        request: impl FnOnce(u64) -> Request,
    ) -> Option<u64> {
        self.bot_requests += 1;
        let number = self.bot_requests;
        let live = self.connections.get_mut(address)?;
        if live.phase.is_some() || !live.send(Command::Community(request(number))) {
            return None;
        }
        if makes_token {
            live.awaits_token = Some(number);
        }
        Some(number)
    }

    /// The bot the request of this number made or gave a new token, with that
    /// token, which is then kept nowhere else.
    pub(in crate::screens::voice) fn take_token(
        &mut self,
        address: &str,
        number: u64,
    ) -> Option<invid_core::bot::Made> {
        let live = self.connections.get_mut(address)?;
        live.awaits_token = live.awaits_token.filter(|n| *n != number);
        let (_, made) = (live.view.as_mut()?.community.made_bot).take_if(|(n, _)| *n == number)?;
        live.send(Command::Community(Request::ForgetBotToken(number)));
        Some(made)
    }

    /// Nobody waits for a bot's token from this server any more.
    pub(in crate::screens::voice) fn forget_token(&mut self, address: &str) {
        let Some(live) = self.connections.get_mut(address) else {
            return;
        };
        if let Some(number) = live.awaits_token.take() {
            live.send(Command::Community(Request::ForgetBotToken(number)));
        }
        if let Some(view) = &mut live.view {
            view.community.made_bot = None;
        }
    }

    /// Whether the priority speaker key is held. A release reaches every
    /// server, since voice may have moved while it was held.
    pub(in crate::screens::voice) fn priority(&self, held: bool) {
        #[cfg(test)]
        self.priorities.borrow_mut().push(held);
        self.keys(held, |remote| remote.priority(held));
    }

    /// Whether the push-to-mute key is held: wherever voice is or goes, the
    /// microphone stays closed.
    pub(in crate::screens::voice) fn push_mute(&self, held: bool) {
        #[cfg(test)]
        self.push_mutes.borrow_mut().push(held);
        self.keys(false, |remote| remote.push_mute(held));
    }

    /// Whether this person's held push-to-talk key is down.
    pub fn push_to_talk(&self, held: Option<bool>) {
        self.keys(held == Some(true), |remote| remote.push_to_talk(held));
    }

    /// Tells the core which whisper lists' keys are held.
    pub(in crate::screens::voice) fn whisper(&self, lists: Vec<String>) {
        #[cfg(test)]
        self.whispers.borrow_mut().push(lists.clone());
        self.keys(!lists.is_empty(), |remote| remote.whisper(lists.clone()));
    }

    /// A press is for the server with voice; a release is for all of them.
    fn keys(&self, press: bool, tell: impl Fn(&Remote)) {
        if press {
            if let Some(remote) = self.voice_live().and_then(|l| l.remote.as_ref()) {
                tell(remote);
            }
        } else {
            self.connections()
                .filter_map(|l| l.remote.as_ref())
                .for_each(tell);
        }
    }

    // ---- Keeping connected -------------------------------------------------

    /// Bookmarks were synced, or can't be now: from here on, the ones that
    /// stay connected are.
    pub fn synced(&mut self, cx: &mut Context<Self>) {
        self.synced = true;
        self.saved_servers_changed(cx);
        self.let_go_of_removed(cx);
        self.keep_up(cx);
    }

    /// Lets go of the Connections to servers that another device removed, or
    /// gave another address: at once, or when voice leaves.
    fn let_go_of_removed(&mut self, cx: &mut Context<Self>) {
        let Some(discovery) = self.backend.as_ref().map(|b| b.discovery.clone()) else {
            return;
        };
        let removed = discovery.removed_elsewhere();
        let joining = self.joining_address();
        let gone: Vec<String> = (self.connections.keys())
            .filter(|a| {
                removed.contains(a)
                    || (self.bookmarks.info(a).is_none() && joining.as_ref() != Some(*a))
            })
            .cloned()
            .collect();
        if gone.is_empty() {
            return;
        }
        for address in &gone {
            self.close_soon(address, cx);
        }
        // They go from the list with the sync after that.
        let wait = cx.background_executor().timer(Duration::from_secs(2));
        cx.spawn(async move |this, cx| {
            wait.await;
            if discovery.sync().await == Ok(true) {
                let _ = this.update(cx, |session, cx| session.saved_servers_changed(cx));
            }
        })
        .detach();
    }

    /// Closes a Connection now, or once voice leaves it.
    pub(super) fn close_soon(&mut self, address: &str, cx: &mut Context<Self>) {
        let voice = self.in_voice().is_some_and(|l| l.address == address);
        match self.connections.get_mut(address) {
            Some(live) if voice => live.closes = true,
            Some(_) => self.drop_connection(address, cx),
            None => {}
        }
    }

    /// Opens every bookmark that stays connected and isn't: not one the
    /// person closed, nor one that ended until they see to it.
    pub fn keep_up(&mut self, cx: &mut Context<Self>) {
        if !self.synced || !self.bookmarks.signed_in {
            return;
        }
        let gone = (self.backend.as_ref())
            .map(|b| b.discovery.removed_elsewhere())
            .unwrap_or_default();
        let wanted: Vec<String> = (self.tree().order().into_iter())
            .filter_map(|i| self.saved.get(i))
            .map(|s| s.address.clone())
            .filter(|a| {
                self.stays(a)
                    && !self.connections.contains_key(a)
                    && !self.closed.contains(a)
                    && !self.ended.contains_key(a)
                    && !gone.contains(a)
                    && !self.connected_as(a)
            })
            .collect();
        for address in wanted {
            self.open(address, Open::Background, cx);
        }
    }

    /// Whether the server of the bookmark at `address` is connected at
    /// another address, until voice leaves it.
    fn connected_as(&self, address: &str) -> bool {
        let Some(id) = (self.bookmarks.info(address)).and_then(|i| i.server_id.as_deref()) else {
            return false;
        };
        self.connections
            .values()
            .any(|l| l.closes && (l.view.as_ref()).is_some_and(|v| v.community.server.id == id))
    }

    /// Turns "Stay connected" on or off for a bookmark, and opens or closes
    /// its Connection. In voice there, it closes once voice leaves.
    pub fn set_stays(&mut self, address: &str, on: bool, cx: &mut Context<Self>) {
        self.bookmarks.layout.set_stays(address, on);
        if on {
            self.closed.remove(address);
            if let Some(live) = self.connections.get_mut(address) {
                live.closes = false;
            }
            self.keep_up(cx);
        } else {
            self.close_soon(address, cx);
            // What it needed no longer matters.
            if self.ended_at(address).is_some_and(|e| e.quiet) {
                self.ended.remove(address);
            }
        }
        cx.notify();
        let Some(b) = &self.backend else { return };
        let job = b.discovery.set_stay_connected(address.to_owned(), on);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |session, cx| {
                if let Err(failure) = result {
                    toast::show(
                        Toast::danger(
                            "Couldn't save",
                            discovery_error(
                                cx,
                                "Cannot save to the protected profile.",
                                "set_stay_connected",
                                failure,
                            ),
                        ),
                        cx,
                    );
                }
                session.saved_servers_changed(cx);
            });
        })
        .detach();
    }

    /// Whether a server isn't connected because the person closed it here.
    pub fn closed_here(&self, address: &str) -> bool {
        self.closed.contains(address)
    }

    /// "Disconnect from this server": closes its Connection until the person
    /// opens it again or the next launch. "Stay connected" stays as it is.
    pub fn disconnect(&mut self, address: &str, cx: &mut Context<Self>) {
        self.closed.insert(address.to_owned());
        self.link_replaced(address);
        self.drop_connection(address, cx);
        if self.remembered.as_ref().is_some_and(|(a, _)| a == address) {
            self.forget();
        }
        // Its page about giving up closes with it.
        self.ended.remove(address);
        cx.notify();
    }

    /// Drops a Connection, whose server sees this device go.
    pub(super) fn drop_connection(&mut self, address: &str, cx: &mut Context<Self>) {
        let loud = self.loud(address);
        if let Some(mut live) = self.connections.remove(address)
            && let Some(s) = &mut self.sounds
        {
            s.end(&mut live.sequence, "disconnected", !loud);
        }
        self.settle_voice(cx);
        cx.notify();
    }

    /// Leaves the voice channel of the server on screen, if this person is
    /// in one there.
    pub fn leave_here(&self) {
        self.send_to(&self.viewed_address(), Command::Leave);
    }

    /// Leaves voice, as the voice bar's Disconnect and its hotkey do. The
    /// server stays connected.
    pub fn leave_voice(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.voice_live() else {
            return;
        };
        let address = live.address.clone();
        let sat = live.channel().is_some();
        // While reconnecting it waits there, for the moment the core would
        // otherwise stay in the channel it goes back to.
        self.send_to(&address, Command::Leave);
        if !live.connected() && sat {
            self.out_of_voice(&address);
            self.save_place((address, None), None);
            self.settle_voice(cx);
        }
        cx.notify();
    }

    /// Signing out: every Connection ends, and the next launch goes nowhere.
    pub fn end_all(&mut self, cx: &mut Context<Self>) {
        let voice = self.voice_live().map(|l| l.address.clone());
        if let Some(address) = voice {
            self.drop_connection(&address, cx);
        }
        self.connections.clear();
        self.ended.clear();
        self.closed.clear();
        self.synced = false;
        self.activity = None;
        self.forget();
        self.settle_voice(cx);
        cx.notify();
    }

    /// Takes the channel out of the view kept while reconnecting: the core
    /// isn't going back to it.
    fn out_of_voice(&mut self, address: &str) {
        let Some(live) = self.connections.get_mut(address) else {
            return;
        };
        if let Some(view) = &mut live.view {
            view.voice.channel = None;
        }
        if let Some(Phase::Reconnecting(r)) = &mut live.phase {
            r.rejoin = None;
        }
    }

    /// Voice is on `address` from now on. The core leaves the channel on the
    /// other server; one that is reconnecting won't go back to its own.
    pub(super) fn voice_on(&mut self, address: &str) {
        self.voice = Some(address.to_owned());
        super::super::stage::voice_on(address);
        let lost: Vec<String> = (self.connections.values())
            .filter(|l| l.address != address && !l.connected() && l.channel().is_some())
            .map(|l| l.address.clone())
            .collect();
        for other in lost {
            self.out_of_voice(&other);
        }
        if let Some(live) = self.connections.get_mut(address) {
            live.background = false;
        }
    }

    /// Whether the Connection to `address` coming and going is heard.
    pub(super) fn loud(&self, address: &str) -> bool {
        !self.quiet
            && self.connection(address).is_some_and(|l| !l.background)
            && self.in_voice().is_none_or(|l| l.address == address)
    }

    /// After anything that may have moved voice: closes what waited for
    /// voice to leave, and points the hotkeys at the server it is on.
    pub(super) fn settle_voice(&mut self, cx: &mut Context<Self>) {
        let voice = self.in_voice().map(|l| l.address.clone());
        if self.voice.is_some() && self.voice != voice {
            self.voice = voice.clone();
        }
        let done: Vec<String> = (self.connections.values())
            .filter(|l| l.closes && voice.as_ref() != Some(&l.address))
            .map(|l| l.address.clone())
            .collect();
        for address in done {
            self.connections.remove(&address);
        }
        // Unchanged keys are left as they are (`Hotkeys::apply`).
        let on = self.voice_address();
        if on != self.hotkeys_on {
            self.hotkeys_on = on;
            self.bind_keys(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{screens::voice::fixtures, state::VoiceSignal};
    use gpui::{Entity, TestAppContext};

    /// In voice here, in Lobby.
    const FNS: &str = "127.0.0.1:44531";
    /// Connected and on screen; in no voice channel of it.
    const STUDY: &str = "203.0.113.10:4443";

    fn two(cx: &mut TestAppContext) -> Entity<VoiceSession> {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session("voice-two-servers", cx));
        session.update(cx, |s, _| {
            s.bookmarks.signed_in = true;
            s.synced = true;
            s.voice = Some(FNS.into());
            s.opened.borrow_mut().clear();
        });
        session
    }

    /// What was sent to a server since the last look.
    fn sent(s: &VoiceSession, address: &str) -> Vec<&'static str> {
        s.connection(address).unwrap().sent.take()
    }

    fn view_of(s: &VoiceSession, address: &str) -> View {
        s.connection(address).unwrap().view.clone().unwrap()
    }

    /// The core's next view of a server, as `change` has it.
    fn changed(
        s: &mut VoiceSession,
        address: &str,
        cx: &mut Context<VoiceSession>,
        change: impl FnOnce(&mut View),
    ) {
        let mut view = view_of(s, address);
        change(&mut view);
        assert!(s.apply(address, Some(Update::Ready(view)), cx));
    }

    #[gpui::test]
    fn two_servers_are_connected_each_with_its_own_view(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            assert_eq!(s.viewed_name(), "Study Hall");
            assert_eq!(s.connected_view().unwrap().community.server.id, "study");
            assert_eq!(s.voice_name(), "Friday Night Squad");
            assert_eq!(
                s.voice_view().unwrap().voice.channel.as_deref(),
                Some("lobby")
            );
            assert!(!s.voice_here());
            // Each has its own channel open, though the ids are the same.
            s.select("gaming".into(), cx);
            s.view_server(FNS, cx);
            assert_eq!(s.shown().as_deref(), Some("lobby"));
            assert_eq!(s.viewed_name(), "Friday Night Squad");
            s.view_server(STUDY, cx);
            assert_eq!(s.shown().as_deref(), Some("gaming"));
        });
    }

    #[gpui::test]
    fn viewing_a_server_connects_leaves_and_joins_nothing(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            for address in [FNS, STUDY, FNS, STUDY] {
                s.view_server(address, cx);
            }
            assert!(s.opened.borrow().is_empty());
            for address in [FNS, STUDY] {
                assert!(s.connection(address).unwrap().connected());
                assert!(sent(s, address).is_empty(), "{address}");
            }
            assert_eq!(s.in_voice().unwrap().address, FNS);
        });
    }

    #[gpui::test]
    fn commands_reach_the_server_they_are_for(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, _| {
            s.send(Command::OpenText("gaming".into()));
            assert_eq!((sent(s, FNS), sent(s, STUDY)), (vec![], vec!["open text"]));
            s.send(Command::StopShare);
            assert_eq!((sent(s, FNS), sent(s, STUDY)), (vec!["stop share"], vec![]));
            // About the person or the computer: everyone hears.
            s.send(Command::State {
                muted: true,
                deafened: false,
            });
            s.request(Request::Status(None));
            s.request(Request::AwayMessage("tea".into()));
            s.send(Command::Away(invid_core::away::Status::Manual, false));
            for address in [FNS, STUDY] {
                assert_eq!(
                    sent(s, address),
                    ["state", "status", "away message", "away"]
                );
            }
        });
    }

    #[gpui::test]
    fn joining_on_another_server_moves_voice_and_keeps_both(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            assert_eq!(
                s.leaves_words().as_deref(),
                Some("You'll leave Lobby on Friday Night Squad.")
            );
            s.join("gaming".into(), cx);
            assert_eq!((sent(s, FNS), sent(s, STUDY)), (vec![], vec!["join"]));
            // Until it worked, voice is where it was.
            changed(s, STUDY, cx, |v| v.voice.joining = true);
            assert_eq!(s.voice_name(), "Friday Night Squad");
            changed(s, STUDY, cx, |v| {
                v.voice.joining = false;
                v.voice.channel = Some("gaming".into());
            });
            assert_eq!(s.voice_name(), "Study Hall");
            assert_eq!(s.leaves_words(), None);
            // The core leaves the other one.
            changed(s, FNS, cx, |v| v.voice.channel = None);
            assert_eq!(s.voice_name(), "Study Hall");
            assert!(s.voice_here());
            assert!(s.connection(FNS).unwrap().connected());
            // The keys act there too, and the whisper lists are its own.
            assert_eq!(s.hotkeys_on.as_deref(), Some(STUDY));
            s.send(Command::StopShare);
            assert!(sent(s, STUDY).contains(&"stop share"));
            assert!(!sent(s, FNS).contains(&"stop share"));
            // The next launch goes back there.
            assert_eq!(
                s.remembered,
                Some((STUDY.to_owned(), Some("gaming".to_owned())))
            );
        });
    }

    #[gpui::test]
    fn voice_that_moved_while_its_server_was_away_isnt_shown_there(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.apply(FNS, Some(Update::Reconnecting(1)), cx);
            assert!(s.in_voice().is_some_and(|l| l.address == FNS));
            changed(s, STUDY, cx, |v| v.voice.channel = Some("lobby".into()));
            assert_eq!(s.in_voice().unwrap().address, STUDY);
            assert_eq!(s.connection(FNS).unwrap().channel(), None);
        });
    }

    #[gpui::test]
    fn leaving_voice_keeps_the_server(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.leave_voice(cx);
            assert_eq!((sent(s, FNS), sent(s, STUDY)), (vec!["leave"], vec![]));
            changed(s, FNS, cx, |v| v.voice.channel = None);
            assert!(s.in_voice().is_none());
            assert!(s.connection(FNS).unwrap().connected());
        });
    }

    #[gpui::test]
    fn a_background_connection_never_lands_in_a_channel(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            let view = view_of(s, STUDY);
            // In voice nowhere, so nothing else keeps it from landing.
            changed(s, FNS, cx, |v| v.voice.channel = None);
            s.connections.remove(STUDY);
            s.heard.borrow_mut().clear();
            s.keep_up(cx);
            assert_eq!(*s.opened.borrow(), [(STUDY.to_owned(), "background")]);
            s.apply(STUDY, Some(Update::Ready(view.clone())), cx);
            assert!(s.joins.borrow().is_empty());
            assert!(s.heard.borrow().is_empty(), "{:?}", s.heard.borrow());
            // One the person opens lands in its default channel.
            s.connect(STUDY, None, None, cx);
            s.apply(STUDY, Some(Update::Ready(view.clone())), cx);
            assert_eq!(*s.joins.borrow(), ["lobby"]);
            // But not out of voice on another server.
            changed(s, FNS, cx, |v| v.voice.channel = Some("lobby".into()));
            s.connect(STUDY, None, None, cx);
            s.apply(STUDY, Some(Update::Ready(view)), cx);
            assert_eq!(s.joins.borrow().len(), 1);
        });
    }

    #[gpui::test]
    fn each_need_has_its_words_and_opens_only_its_server(cx: &mut TestAppContext) {
        let print = [7; 32];
        for (error, ended, words) in [
            (
                Error::PasswordRequired,
                Ended::Password(model::Asked::Needed),
                "password",
            ),
            (
                Error::Discovery(Failure::Untrusted(print)),
                Ended::Untrusted(print),
                "Fingerprint",
            ),
            (
                Error::Discovery(Failure::Changed(print)),
                Ended::Certificate(print),
                "certificate",
            ),
            (Error::Identity, Ended::Identity, "identity"),
        ] {
            let session = two(cx);
            session.update(cx, |s, cx| {
                s.connections.remove(STUDY);
                s.keep_up(cx);
                s.apply(STUDY, Some(Update::Ended(error.clone())), cx);
                let at = s.ended_at(STUDY).unwrap();
                assert_eq!(at.why, ended);
                assert!(at.quiet, "it was only in the background");
                assert_eq!(s.server_signal(STUDY).state, ServerState::Needs);
                let page =
                    model::connection_view(None, Some(&ended), &at.name, &at.address).unwrap();
                let all = format!("{page:?}").to_lowercase();
                assert!(all.contains(&words.to_lowercase()), "{words}: {all}");
                // It waits for the person, and the other goes on.
                s.keep_up(cx);
                assert!(s.connection(STUDY).is_none());
                s.opened.borrow_mut().clear();
                s.connect(STUDY, None, None, cx);
                assert_eq!(*s.opened.borrow(), [(STUDY.to_owned(), "person")]);
                assert!(s.ended_at(STUDY).is_none());
                assert_eq!(s.in_voice().unwrap().address, FNS);
                assert!(s.connection(FNS).unwrap().connected());
            });
            assert!(cx.update(|cx| crate::ui::toast::showing(cx)).is_none());
        }
    }

    #[gpui::test]
    fn a_message_is_told_unless_its_channel_is_on_screen_there(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.focused = true;
            // The channel open on screen: Study Hall's lobby.
            s.visible = Some("lobby".into());
            let alert = |s: &mut VoiceSession, address: &str, channel: &str, seq, cx: &mut _| {
                changed(s, address, cx, |v| {
                    v.text.alert = Some(Arc::new(invid_core::text::Alert {
                        seq,
                        channel: channel.into(),
                        message_id: seq,
                        author_id: 1,
                        kind: Default::default(),
                        author: "ana".into(),
                        shown_name: None,
                        text: "hi".into(),
                        attachments: 0,
                        mentioned: false,
                    }));
                });
                std::mem::take(&mut *s.notified.borrow_mut())
            };
            assert!(alert(s, STUDY, "lobby", 1, cx).is_empty());
            // The other server's channel has the same id, and isn't.
            let told = alert(s, FNS, "lobby", 1, cx);
            assert_eq!(told.len(), 1);
            assert!(told[0].0.ends_with(FNS), "{told:?}");
            let told = alert(s, STUDY, "gaming", 2, cx);
            assert!(told[0].0.ends_with(STUDY), "{told:?}");
            // Told once.
            assert!(alert(s, STUDY, "gaming", 2, cx).is_empty());
        });
    }

    #[gpui::test]
    fn each_server_has_its_own_signal(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            let badge = |mentions, unread| {
                let badge = invid_core::text::Badge {
                    unread,
                    mentions,
                    ..Default::default()
                };
                Arc::new(HashMap::from([("gaming".to_owned(), badge)]))
            };
            changed(s, FNS, cx, |v| v.text.badges = badge(2, 3));
            changed(s, STUDY, cx, |v| v.text.badges = badge(1, 1));
            let signal = |state, mentions, unread, voice| ServerSignal {
                state,
                mentions,
                unread,
                voice,
            };
            let connected = ServerState::Connected;
            assert_eq!(s.server_signal(FNS), signal(connected, 2, true, true));
            assert_eq!(s.server_signal(STUDY), signal(connected, 1, true, false));
            // The Voice tool counts them all.
            assert_eq!(super::super::signal(s), VoiceSignal::Mentions(3));
            s.apply(STUDY, Some(Update::Reconnecting(1)), cx);
            assert_eq!(s.server_signal(STUDY).state, ServerState::Waiting);
            assert_eq!(super::super::signal(s), VoiceSignal::Mentions(2));
            s.apply(STUDY, Some(Update::Ended(Error::Transport)), cx);
            assert_eq!(s.server_signal(STUDY).state, ServerState::Lost);
            s.disconnect(STUDY, cx);
            assert_eq!(s.server_signal(STUDY), ServerSignal::default());
        });
    }

    #[gpui::test]
    fn unread_follows_what_is_muted_and_read(cx: &mut TestAppContext) {
        use invid_core::voice_settings::{ChannelNotify, ServerNotify};
        let session = two(cx);
        session.update(cx, |s, cx| {
            let id = {
                let view = view_of(s, STUDY);
                (view.channels.iter().filter_map(model::channel).next())
                    .map(|c| c.id.to_owned())
                    .unwrap()
            };
            let unread = |channel: &str, unread, mentions| {
                let badge = invid_core::text::Badge {
                    unread,
                    mentions,
                    ..Default::default()
                };
                Arc::new(HashMap::from([(channel.to_owned(), badge)]))
            };
            let told = |s: &VoiceSession| {
                let signal = s.server_signal(STUDY);
                (signal.unread, signal.mentions)
            };
            changed(s, FNS, cx, |v| v.text.badges = Default::default());
            changed(s, STUDY, cx, |v| v.text.badges = unread(&id, 4, 0));
            assert_eq!(told(s), (true, 0));
            // Nothing the Voice tool, the tray or the title counts.
            assert_eq!(super::super::signal(s), VoiceSignal::Connected);
            // Muted after it came: the channel, or the server.
            let mut channel = ServerNotify::default();
            channel.set_channel(
                &id,
                ChannelNotify {
                    muted: true,
                    ..Default::default()
                },
            );
            let server = ServerNotify {
                muted: true,
                ..Default::default()
            };
            for muted in [channel, server] {
                changed(s, STUDY, cx, |v| v.community.notify = Arc::new(muted));
                assert_eq!(told(s), (false, 0));
            }
            changed(s, STUDY, cx, |v| v.community.notify = Default::default());
            assert_eq!(told(s), (true, 0));
            // Read, or in a channel that is no longer there.
            changed(s, STUDY, cx, |v| v.text.badges = Default::default());
            assert_eq!(told(s), (false, 0));
            changed(s, STUDY, cx, |v| v.text.badges = unread("gone", 4, 0));
            assert_eq!(told(s), (false, 0));
            // A mention has the dot beside its count.
            changed(s, STUDY, cx, |v| v.text.badges = unread(&id, 0, 2));
            assert_eq!(told(s), (true, 2));
        });
    }

    fn secret(text: &str) -> Option<Zeroizing<String>> {
        Some(Zeroizing::new(text.to_owned()))
    }

    #[gpui::test]
    fn a_typed_password_is_saved_once_the_server_took_it(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            let view = view_of(s, STUDY);
            let saved = |s: &VoiceSession| std::mem::take(&mut *s.kept_passwords.borrow_mut());
            let ready = |s: &mut VoiceSession, cx: &mut Context<VoiceSession>| {
                s.apply(STUDY, Some(Update::Ready(view.clone())), cx);
            };
            // Off unless ticked.
            s.connect(STUDY, secret("one"), None, cx);
            ready(s, cx);
            assert!(saved(s).is_empty() && s.bookmarks.password(STUDY).is_none());
            // Ticked, and refused: nothing is saved, and it stays ticked.
            s.set_save_typed(true, cx);
            s.connect(STUDY, secret("two"), None, cx);
            s.ended(STUDY, Error::WrongPassword, cx);
            assert!(saved(s).is_empty() && s.saves_typed(STUDY));
            s.connect(STUDY, secret("three"), None, cx);
            assert!(saved(s).is_empty());
            ready(s, cx);
            assert_eq!(saved(s), [(STUDY.to_owned(), "three".to_owned())]);
            assert!(s.bookmarks.password(STUDY).is_some());
            // From then on it is ticked by itself, there only.
            assert!(s.saves_typed(STUDY) && !s.saves_typed(FNS));
            // Unticked, the one saved goes.
            s.set_save_typed(false, cx);
            s.connect(STUDY, secret("four"), None, cx);
            ready(s, cx);
            assert!(saved(s).is_empty() && s.bookmarks.password(STUDY).is_none());
            // Nowhere to be read.
            assert!(!format!("{:?} {:?}", s.flow, s.bookmarks).contains("three"));
        });
    }

    #[gpui::test]
    fn a_refused_saved_password_asks_and_is_not_tried_again(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.save_password(STUDY, secret("old").unwrap(), cx);
            s.drop_connection(STUDY, cx);
            s.keep_up(cx);
            assert_eq!(*s.opened.borrow(), [(STUDY.to_owned(), "background")]);
            s.ended(STUDY, Error::SavedPasswordOver, cx);
            let ended = s.ended_at(STUDY).unwrap();
            assert_eq!(ended.why, Ended::Password(model::Asked::Saved));
            assert!(ended.quiet);
            assert_eq!(s.server_signal(STUDY).state, ServerState::Needs);
            // Still saved, and nothing opens it again.
            assert!(s.bookmarks.password(STUDY).unwrap().refused);
            s.keep_up(cx);
            assert_eq!(s.opened.borrow().len(), 1);
            // Opened by the person it says the same: not sent, but refused.
            s.connect(STUDY, None, None, cx);
            s.ended(STUDY, Error::PasswordRequired, cx);
            let why = s.ended_at(STUDY).unwrap().why.clone();
            assert_eq!(why, Ended::Password(model::Asked::Saved));
            // A new one connects it.
            s.opened.borrow_mut().clear();
            s.save_password(STUDY, secret("new").unwrap(), cx);
            assert!(!s.bookmarks.password(STUDY).unwrap().refused);
            assert_eq!(*s.opened.borrow(), [(STUDY.to_owned(), "background")]);
        });
    }

    #[gpui::test]
    fn a_saved_password_goes_with_its_bookmark(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            let keep = |s: &mut VoiceSession, cx: &mut Context<VoiceSession>| {
                s.save_password(STUDY, secret("x").unwrap(), cx);
                assert!(s.bookmarks.password(STUDY).is_some());
            };
            keep(s, cx);
            s.forget_password(STUDY, cx);
            assert!(s.bookmarks.password(STUDY).is_none());
            keep(s, cx);
            s.forget_identity(STUDY, cx);
            assert!(s.bookmarks.password(STUDY).is_none());
            // Leaving the server.
            keep(s, cx);
            s.ended(STUDY, Error::Left, cx);
            assert!(s.bookmarks.password(STUDY).is_none());
            // Signed out, nobody's are shown.
            keep(s, cx);
            s.set_account(Some("ben".into()), cx);
            assert!(s.bookmarks.password(STUDY).is_some());
            s.set_account(None, cx);
            assert!(s.bookmarks.password(STUDY).is_none());
            keep(s, cx);
            let moved = "elsewhere:9987";
            drop(s.edit_bookmark(STUDY.into(), "Study".into(), moved.into(), cx));
            assert!(s.bookmarks.passwords.is_empty());
            s.save_password(moved, secret("x").unwrap(), cx);
            s.remove(moved, cx);
            assert!(s.bookmarks.passwords.is_empty());
        });
    }

    #[gpui::test]
    fn removing_a_bookmark_closes_only_its_connection(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.remove(STUDY, cx);
            assert!(s.connection(STUDY).is_none());
            assert!(s.connection(FNS).unwrap().connected());
            assert_eq!(s.addresses(), [FNS]);
            assert_eq!(s.viewed_address(), FNS);
        });
    }

    #[gpui::test]
    fn signing_out_ends_all(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.end_all(cx);
            assert!(s.connections.is_empty() && s.in_voice().is_none());
            assert_eq!(s.remembered, None);
            // Nothing comes back until whoever signs in next was synced.
            s.keep_up(cx);
            assert!(s.connections.is_empty() && s.opened.borrow().is_empty());
        });
    }

    #[gpui::test]
    fn stay_connected_closes_and_opens(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.set_stays(STUDY, false, cx);
            assert!(s.connection(STUDY).is_none() && !s.stays(STUDY));
            s.keep_up(cx);
            assert!(s.opened.borrow().is_empty());
            s.set_stays(STUDY, true, cx);
            assert_eq!(*s.opened.borrow(), [(STUDY.to_owned(), "background")]);
            // In voice there: not under the person, but once they left.
            s.set_stays(FNS, false, cx);
            assert_eq!(s.in_voice().unwrap().address, FNS);
            changed(s, FNS, cx, |v| v.voice.channel = None);
            assert!(s.connection(FNS).is_none());
            assert!(s.connection(STUDY).is_some());
        });
    }

    #[gpui::test]
    fn a_server_disconnected_from_stays_so_until_opened(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.disconnect(STUDY, cx);
            s.keep_up(cx);
            assert!(s.connection(STUDY).is_none());
            assert!(s.stays(STUDY), "its setting is as it was");
            s.connect(STUDY, None, None, cx);
            assert!(!s.closed_here(STUDY));
        });
    }

    #[gpui::test]
    fn a_dialog_stays_with_its_server_while_another_is_viewed(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.connections.remove(STUDY);
            s.open_connect(Some(STUDY), cx);
            s.submit_connect(STUDY.into(), None, cx);
            s.view_server(FNS, cx);
            s.apply(STUDY, Some(Update::Ended(Error::PasswordRequired)), cx);
            let flow = s.flow.as_ref().unwrap();
            assert_eq!(flow.server.as_deref(), Some(STUDY));
            assert!(flow.needs_password && !flow.busy);
            // The password given connects that one alone.
            s.opened.borrow_mut().clear();
            s.submit_connect(STUDY.into(), Some(Zeroizing::new("hush".into())), cx);
            assert_eq!(*s.opened.borrow(), [(STUDY.to_owned(), "person")]);
            assert_eq!(s.in_voice().unwrap().address, FNS);
        });
    }

    #[gpui::test]
    fn the_address_of_a_connected_server_only_shows_it(cx: &mut TestAppContext) {
        let session = two(cx);
        session.update(cx, |s, cx| {
            s.view_server(FNS, cx);
            s.open_connect(None, cx);
            s.submit_connect(STUDY.into(), None, cx);
            assert!(s.flow.is_none());
            assert_eq!(s.viewed_address(), STUDY);
            assert!(s.opened.borrow().is_empty());
        });
    }

    #[test]
    fn two_servers_never_share_a_picture_or_a_frame() {
        use crate::screens::voice::{pictures, stage};
        let key = pictures::emoji_key("e1");
        assert_ne!(
            pictures::on_server(FNS, &key),
            pictures::on_server(STUDY, &key)
        );
        let frame = crate::video_frame(2, 2, vec![0; 16]).unwrap();
        // A person no other test's store has.
        const WHO: u64 = 987_654;
        stage::voice_on(FNS);
        stage::put(WHO, frame);
        assert!(stage::latest(WHO).is_some());
        stage::voice_on(STUDY);
        assert!(stage::latest(WHO).is_none());
    }
}
