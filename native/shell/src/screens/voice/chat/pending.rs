//! Messages on their way in a channel's chat (`crate::outbox`), as direct
//! messages have them: the box empties on Enter, the message shows at once
//! at the end of the chat as a pending row (its pictures read from this
//! computer), and the server's message takes its place. Kept per server
//! and channel while the app runs, so switching channels or reconnecting
//! loses and repeats nothing; quitting drops any still pending.
use super::*;
use crate::outbox::{Outbox, Stage};
use crate::ui::pending_media::{PendingStatus, PendingTile, Tile};
use invid_core::command::Invocation;
use invid_core::text::{Post, Sending, VoiceUpload};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

/// Numbers for `Command::Post`, unique while the app runs.
static NONCE: AtomicU64 = AtomicU64::new(1);
/// Keys for pending messages, unique while the app runs.
static KEY: AtomicU64 = AtomicU64::new(1);

/// A file going with a pending message, and its picture decoded here.
#[derive(Clone)]
pub(super) struct PendingFile {
    path: PathBuf,
    name: String,
    /// None for a file the core will refuse as of no kind it sends.
    kind: Option<MediaKind>,
    size: u64,
    pub(super) image: Option<Arc<RenderImage>>,
}

/// What a pending channel message sends.
#[derive(Clone)]
pub(super) struct ChannelDraft {
    body: String,
    /// What it asks a bot for, which `body` is the words of.
    command: Option<Invocation>,
    reply: Option<u64>,
    pub(super) files: Vec<PendingFile>,
    voice: Option<VoiceUpload>,
    /// When it was written, in ms.
    created_at: u64,
    /// The attempt under way: its number and the connection it went on.
    attempt: Option<(u64, u64)>,
    /// The message the server made of it, once Sent.
    sent_as: Option<u64>,
    /// A command that failed and may have arrived all the same.
    unsure: bool,
    /// Its link preview, ready or awaited.
    pub(super) preview: super::preview::DraftPreview,
}

#[cfg(test)]
impl ChannelDraft {
    pub(super) fn unsure(&self) -> bool {
        self.unsure
    }
}

/// Pending messages by server address and channel.
pub(super) type Outboxes = HashMap<(String, String), Outbox<u64, ChannelDraft>>;

/// What kind of attachment a file will be, and its type, by extension
/// (the core checks the bytes before sending).
fn kind_of(path: &std::path::Path) -> (Option<MediaKind>, &'static str) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => (Some(MediaKind::Image), "image/png"),
        "jpg" | "jpeg" => (Some(MediaKind::Image), "image/jpeg"),
        "gif" => (Some(MediaKind::Image), "image/gif"),
        "webp" => (Some(MediaKind::Image), "image/webp"),
        "mp4" => (Some(MediaKind::Video), "video/mp4"),
        "webm" => (Some(MediaKind::Video), "video/webm"),
        "m4a" => (Some(MediaKind::Audio), "audio/mp4"),
        "mp3" => (Some(MediaKind::Audio), "audio/mpeg"),
        "opus" | "ogg" => (Some(MediaKind::Audio), "audio/ogg"),
        "wav" => (Some(MediaKind::Audio), "audio/wav"),
        _ => (None, ""),
    }
}

/// The largest picture read to show while it is sent; larger ones are
/// refused by the core anyway.
const READ_LIMIT: u64 = 64 * 1024 * 1024;

/// The core's word for a request that got no answer.
pub(super) const LOST: &str = "The connection was lost.";
/// A command that may have reached its bot, though nobody said so.
const UNSURE: &str = "The connection dropped before the server confirmed this.";

/// Why a row failed that may have been sent all the same. A message sent
/// twice is only said twice; a command is done twice, and says so.
fn unsure(out: &mut Outbox<u64, ChannelDraft>, key: u64, why: &str) {
    let command = out.get(&key).is_some_and(|p| p.draft.command.is_some());
    let why = if command { UNSURE } else { why };
    if out.failed(&key, Some(why.into()))
        && let Some(p) = out.get_mut(&key)
    {
        p.draft.unsure = command;
    }
}

/// Moves one pending row by the core's word on its attempt: `server` is
/// the connection now up to the server it was written for and what is sent
/// on it, None without one.
/// A row given up on (Failed, or queued again by Retry) keeps its last
/// attempt: the live record may yet say it was taken.
fn follow(
    out: &mut Outbox<u64, ChannelDraft>,
    key: u64,
    server: Option<(u64, &std::collections::BTreeMap<u64, Sending>)>,
) {
    let Some((nonce, on)) = out.get(&key).and_then(|p| p.draft.attempt) else {
        return;
    };
    let Some((connection, sends)) = server else {
        unsure(
            out,
            key,
            "The connection to the server ended before it was sent.",
        );
        return;
    };
    match sends.get(&nonce) {
        Some(Sending::Uploading(percent)) => {
            out.progress(&key, *percent);
        }
        Some(Sending::Confirming) => {
            out.uploaded(&key);
        }
        Some(Sending::Sent(id)) => {
            if out.sent(&key)
                && let Some(p) = out.get_mut(&key)
            {
                p.draft.sent_as = Some(*id);
            }
        }
        Some(Sending::Failed(why)) if why == LOST => unsure(out, key, why),
        Some(Sending::Failed(why)) => {
            out.failed(&key, Some(why.clone()));
        }
        // Not heard of on this connection: it went on one that dropped.
        None if on != connection => {
            unsure(out, key, "The connection dropped before it was sent.");
        }
        None => {}
    }
}

impl Chat {
    /// The pending messages of the channel on screen.
    pub(super) fn pending_here(&self) -> Option<&Outbox<u64, ChannelDraft>> {
        let place = (self.server.clone()?, self.shown.clone()?);
        self.outbox.get(&place)
    }

    pub(super) fn pending_count(&self) -> usize {
        self.pending_here().map_or(0, |out| out.items().len())
    }

    /// What the pending rows on screen look like, hashed: a change asks
    /// for them to be measured again.
    pub(super) fn pending_shape(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for p in self.pending_here().map_or(&[][..], |out| out.items()) {
            p.key.hash(&mut h);
            std::mem::discriminant(&p.stage).hash(&mut h);
            p.draft
                .files
                .iter()
                .for_each(|f| f.image.is_some().hash(&mut h));
            let made = p.draft.preview.made();
            made.is_some().hash(&mut h);
            made.is_some_and(|m| m.image.is_some()).hash(&mut h);
        }
        h.finish()
    }

    /// Enter on a new message or reply: the box empties and the message
    /// waits its turn as a pending row.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn post(
        &mut self,
        channel: String,
        body: String,
        reply: Option<u64>,
        paths: Vec<PathBuf>,
        voice: Option<VoiceUpload>,
        preview: super::preview::DraftPreview,
        command: Option<Invocation>,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.server.clone() else {
            return;
        };
        let files: Vec<PendingFile> = paths
            .into_iter()
            .map(|path| {
                let (kind, _) = kind_of(&path);
                PendingFile {
                    name: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    size: std::fs::metadata(&path).map_or(0, |m| m.len()),
                    kind,
                    path,
                    image: None,
                }
            })
            .collect();
        let key = KEY.fetch_add(1, Ordering::Relaxed);
        let place = (server, channel);
        // Pictures are read and decoded away from the window, as the sent
        // message's will be, and shown once ready.
        let still = cx.reduce_motion();
        for (index, file) in files.iter().enumerate() {
            let (kind, mime) = kind_of(&file.path);
            if kind != Some(MediaKind::Image) || file.size > READ_LIMIT {
                continue;
            }
            let path = file.path.clone();
            let decode = cx.background_executor().spawn(async move {
                let bytes = std::fs::read(&path).ok()?;
                media::decode(&bytes, mime, still)
            });
            let place = place.clone();
            cx.spawn(async move |this, cx| {
                let image = decode.await;
                let _ = this.update(cx, |chat, cx| {
                    if let Some(file) = chat
                        .outbox
                        .get_mut(&place)
                        .and_then(|out| out.get_mut(&key))
                        .and_then(|p| p.draft.files.get_mut(index))
                    {
                        file.image = image;
                        chat.sync(cx);
                    }
                });
            })
            .detach();
        }
        self.outbox.entry(place).or_default().push(
            key,
            ChannelDraft {
                body,
                command,
                reply,
                files,
                voice,
                created_at: super::super::session::now_ms(),
                attempt: None,
                sent_as: None,
                unsure: false,
                preview,
            },
        );
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        self.sync(cx);
    }

    /// A command, as a message of its words on its way.
    pub(super) fn ask_bot(
        &mut self,
        channel: String,
        body: String,
        command: Invocation,
        reply: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let (files, preview) = (Vec::new(), Default::default());
        self.post(
            channel,
            body,
            reply,
            files,
            None,
            preview,
            Some(command),
            cx,
        );
    }

    /// Retry on a pending message that couldn't be sent.
    pub(super) fn retry_post(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(out) = self.place().and_then(|p| self.outbox.get_mut(&p)) else {
            return;
        };
        if out.retry(&key) {
            self.sync(cx);
        }
    }

    /// Remove on a pending message that couldn't be sent.
    pub(super) fn remove_post(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(place) = self.place() else {
            return;
        };
        if let Some(out) = self.outbox.get_mut(&place)
            && out.get(&key).is_some_and(|p| !p.stage.going())
        {
            out.remove(&key);
            if out.is_empty() {
                self.outbox.remove(&place);
            }
            self.sync(cx);
        }
    }

    fn place(&self) -> Option<(String, String)> {
        Some((self.server.clone()?, self.shown.clone()?))
    }

    /// Follows the core's word on each message going (`TextView::sends`),
    /// replaces those the chat now lists, and starts the next of each
    /// channel. Called whenever the session changes.
    pub(super) fn track_sends(&mut self, session: &VoiceSession, messages: &[Message]) {
        // The server a message is for sends it, whichever is on screen. Of
        // one reconnecting nothing is said until it is back.
        type Server = Option<(u64, Arc<std::collections::BTreeMap<u64, Sending>>)>;
        let on = |address: &str| -> Option<Server> {
            let Some(live) = session.connection(address) else {
                return Some(None);
            };
            let view = live.now()?;
            Some(Some((view.voice.connection, view.text.sends.clone())))
        };
        let shown = self.place();
        // A sent message's pictures, and its card's, kept for its row.
        type Shown = Option<Arc<RenderImage>>;
        let mut replaced: Vec<(u64, Vec<Shown>, Shown)> = Vec::new();
        for (place, out) in self.outbox.iter_mut() {
            let Some(server) = on(&place.0) else {
                continue;
            };
            let keys: Vec<u64> = out.items().iter().map(|p| p.key).collect();
            for key in keys {
                let Some(p) = out.get(&key) else { continue };
                if p.stage == Stage::Sent {
                    let id = p.draft.sent_as.unwrap_or(0);
                    let listed = messages.iter().any(|m| m.id == id)
                        || messages.last().is_some_and(|m| m.id > id);
                    if shown.as_ref() != Some(place) || listed {
                        let gone = out.remove(&key);
                        if shown.as_ref() == Some(place)
                            && let Some(gone) = gone
                        {
                            let card = gone.draft.preview.made().and_then(|m| m.image.clone());
                            let images = gone.draft.files.into_iter().map(|f| f.image);
                            replaced.push((id, images.collect(), card));
                        }
                    }
                    continue;
                }
                follow(out, key, server.as_ref().map(|(on, sends)| (*on, &**sends)));
            }
        }
        self.outbox.retain(|_, out| !out.is_empty());
        // The pictures decoded here stand for the sent ones, so they don't
        // load again.
        for (id, images, card) in replaced {
            for (index, image) in images.into_iter().enumerate() {
                if let Some(image) = image {
                    self.pictures
                        .entry((id, index))
                        .or_insert(Picture::Ready(image));
                }
            }
            if let Some(image) = card {
                self.pictures
                    .entry((id, invid_core::text::PREVIEW))
                    .or_insert(Picture::Ready(image));
            }
        }
        // The next of each channel goes.
        for (place, out) in self.outbox.iter_mut() {
            let Some(Some((connection, _))) = on(&place.0) else {
                continue;
            };
            // One sent before its link preview was ready waits for it, and
            // those after it wait their turn.
            let first = out.items().iter().find(|p| p.stage == Stage::Queued);
            if first.is_some_and(|p| p.draft.preview.waiting()) {
                continue;
            }
            let Some(next) = out.start() else {
                continue;
            };
            let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
            next.draft.attempt = Some((nonce, connection));
            next.draft.unsure = false;
            let (key, draft) = (next.key, &next.draft);
            let post = Post {
                nonce,
                channel: place.1.clone(),
                body: draft.body.clone(),
                reply: draft.reply,
                paths: draft.files.iter().map(|f| f.path.clone()).collect(),
                voice: draft.voice.clone(),
                preview: draft.preview.card(),
            };
            let send = match draft.command.clone() {
                Some(command) => Command::Invoke(post, command),
                None => Command::Post(post),
            };
            session.send_to(&place.0, send);
            // Nothing to count up: a spinner until the server has it.
            if draft.files.is_empty() {
                out.uploaded(&key);
            }
        }
    }

    /// A pending message's row, drawn as the user's own message will be:
    /// its text, and its pictures from this computer with how far they have
    /// got, then where it is or Retry and Remove.
    pub(super) fn pending_line(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(p) = self
            .pending_here()
            .and_then(|out| out.items().get(n))
            .cloned()
        else {
            return div().into_any_element();
        };
        let session = self.session.read(cx);
        let Some(view) = session.connected_view().cloned() else {
            return div().into_any_element();
        };
        let me = view.board.standing.me;
        let member = view.members.iter().find(|m| m.id == me);
        let author = member.map_or_else(|| "You".to_owned(), |m| m.shown().to_owned());
        let avatar_url = member.and_then(|m| m.avatar.clone());
        let key = p.key;
        let stage = p.stage.clone();
        let draft = &p.draft;
        // Grouped with the message before it as the sent one will be.
        let before: Option<(u64, u64, bool)> = if n == 0 {
            (self.messages.last()).map(|m| {
                (
                    m.author_id,
                    m.created_at,
                    matches!(m.content, Content::Deleted),
                )
            })
        } else {
            (self.pending_here().and_then(|out| out.items().get(n - 1)))
                .map(|q| (me, q.draft.created_at, false))
        };
        let grouped = draft.reply.is_none()
            && before.is_some_and(|(author, at, deleted)| {
                author == me && draft.created_at.saturating_sub(at) < 7 * 60 * 1000 && !deleted
            });
        let colour = view
            .community
            .author_colour(me, &view.members)
            .as_deref()
            .and_then(style::hex_colour);
        // The text as it will read, formatted.
        let id = u64::MAX - key;
        let line = Message {
            id,
            author: author.clone(),
            author_id: me,
            author_avatar: avatar_url.clone(),
            created_at: draft.created_at,
            edited: false,
            mine: true,
            reply_to: draft.reply,
            quote: None,
            filenames: Vec::new(),
            pinned: false,
            reactions: Vec::new(),
            reactors: Vec::new(),
            attachments: Vec::new(),
            content: Content::Text {
                body: draft.body.clone(),
                verified: true,
                attachments: draft.files.len(),
            },
            poll: None,
            preview: None,
            ..Message::default()
        };
        let custom: Vec<String> = view
            .community
            .emojis
            .iter()
            .map(|e| e.name.clone())
            .collect();
        let text = (!draft.body.is_empty()).then(|| {
            let is_custom = |n: &str| custom.iter().any(|c| c == n);
            let parts = match &draft.command {
                Some(command) => super::command::parts(&view, command, &is_custom),
                None => lines::formatted(&draft.body, &is_custom),
            };
            let pieces: Vec<Piece> = lines::read_pieces(&parts).cloned().collect();
            let emoji_pictures = self.emoji_pictures(&pieces, &view, cx);
            let rich = self.rich(
                &line,
                &parts,
                false,
                &view,
                emoji_pictures,
                cx.entity().downgrade(),
            );
            let used = (draft.command.as_ref()).map(|c| super::command::used(&view, c));
            div().opacity(0.6).child(rich).children(used)
        });
        let card = self.pending_card(id, &draft.preview);
        // The pictures at the size the sent message gives them.
        let images = draft
            .files
            .iter()
            .filter(|f| f.kind == Some(MediaKind::Image))
            .count();
        let many = images > 1;
        let mut gallery = Vec::new();
        let mut others = Vec::new();
        for (i, file) in draft.files.iter().enumerate() {
            let element = (id as usize).wrapping_mul(8) + i;
            if file.kind == Some(MediaKind::Image) {
                let size = match &file.image {
                    Some(image) => {
                        let s = image.size(0);
                        let (mw, mh) = if many { (240., 180.) } else { (400., 300.) };
                        media::fit(s.width.0 as f32, s.height.0 as f32, mw, mh)
                    }
                    None if many => (240., 180.),
                    None => (320., 180.),
                };
                gallery.push(
                    PendingTile::new(
                        ("vpending-img", element),
                        Tile::Picture(file.image.clone()),
                        &stage,
                        size,
                    )
                    .radius(theme::RADIUS_PANEL),
                );
            } else {
                let icon = match file.kind {
                    Some(MediaKind::Video) => "movie",
                    Some(_) => "graphic_eq",
                    None => "attach_file",
                };
                others.push(PendingTile::new(
                    ("vpending-file", element),
                    Tile::File {
                        icon: icon.into(),
                        name: file.name.clone().into(),
                        detail: model::format_bytes(file.size).into(),
                    },
                    &stage,
                    (0., 0.),
                ));
            }
        }
        if let Some(voice) = &draft.voice {
            others.push(PendingTile::new(
                ("vpending-voice", id as usize),
                Tile::File {
                    icon: "mic".into(),
                    name: "Voice message".into(),
                    detail: crate::ui::voice_note::clock(f64::from(voice.info.duration_ms) / 1000.)
                        .into(),
                },
                &stage,
                (0., 0.),
            ));
        }
        let status = PendingStatus::new(("vpending-status", id as usize), &stage)
            .when(draft.unsure, |s| s.twice("The bot may get this twice."))
            .on_retry({
                let this = cx.entity().downgrade();
                move |_, cx| {
                    let _ = this.update(cx, |c, cx| c.retry_post(key, cx));
                }
            })
            .on_remove({
                let this = cx.entity().downgrade();
                move |_, cx| {
                    let _ = this.update(cx, |c, cx| c.remove_post(key, cx));
                }
            });
        let replying = draft.reply.and_then(|rid| {
            let original = self.messages.iter().find(|m| m.id == rid)?;
            let words: String = match &original.content {
                Content::Text { .. } => super::command::plain(&view, original),
                _ => String::new(),
            };
            let words: String = words.chars().take(160).collect();
            let author = original.kind.short_name(view.message_author(original));
            Some((author, original.kind, words))
        });
        let picture = (!grouped)
            .then(|| self.avatar(avatar_url.as_deref(), cx))
            .flatten();
        let mut avatar = Avatar::new(author.clone()).size(theme::sp(32.)).round(true);
        if let Some(p) = picture {
            avatar = avatar.picture(p);
        }
        let time = invid_core::local_time::clock_time((draft.created_at / 1000) as i64);
        let row = div()
            .id(("vpending", id as usize))
            .role(gpui::Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{author}: {}. {}",
                match &draft.command {
                    Some(command) => super::command::words(&view, command),
                    None => draft.body.clone(),
                },
                crate::ui::pending_media::spoken(&stage)
            )))
            .relative()
            .w_full()
            .min_h(theme::sp(34.))
            .flex()
            .flex_col()
            .pl(theme::sp(8.))
            .pr(theme::sp(8.))
            .pt(theme::sp(2.))
            .pb(theme::sp(2.))
            .rounded(theme::RADIUS_CONTROL)
            .border_l_2()
            .border_color(gpui::transparent_black())
            .children(replying.map(|(author, kind, words)| {
                let tag = crate::ui::tag::Tag::for_author(kind);
                let tagged = tag.is_some();
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(4.))
                    .ml(theme::sp(16.))
                    .mb(theme::sp(2.))
                    .pl(theme::sp(28.))
                    .h(theme::sp(20.))
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(div().flex_none().child(if tagged {
                        format!("Replying to {author}")
                    } else {
                        format!("Replying to {author}:")
                    }))
                    .children(tag.map(|tag| div().flex_none().child(tag)))
                    .child(div().min_w_0().truncate().child(words))
            }))
            .child(
                div()
                    .flex()
                    .gap(theme::sp(12.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .justify_end()
                            .w(theme::sp(32.))
                            .when(!grouped, |d| d.child(avatar)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .when(!grouped, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_baseline()
                                        .gap(theme::sp(8.))
                                        .h(theme::sp(21.))
                                        .text_size(theme::sp(14.))
                                        .line_height(theme::sp(21.))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colour.unwrap_or(theme::TEXT))
                                                .child(author.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .text_size(theme::TEXT_META)
                                                .text_color(theme::TEXT_3)
                                                .child(time),
                                        ),
                                )
                            })
                            .children(text)
                            .children(card)
                            .when(!gallery.is_empty(), |d| {
                                d.child(
                                    div()
                                        .mt(theme::sp(6.))
                                        .flex()
                                        .flex_wrap()
                                        .gap(theme::sp(4.))
                                        .max_w(theme::sp(520.))
                                        .children(gallery),
                                )
                            })
                            .when(!others.is_empty(), |d| {
                                d.child(
                                    div()
                                        .mt(theme::sp(6.))
                                        .flex()
                                        .flex_wrap()
                                        .gap(theme::sp(8.))
                                        .children(others),
                                )
                            })
                            .child(div().mt(theme::sp(4.)).child(status)),
                    ),
            );
        div()
            .w_full()
            .flex()
            .flex_col()
            .px(theme::sp(20.))
            .pt(theme::sp(if grouped { 0. } else { 12. }))
            .child(row)
            .into_any_element()
    }

    /// A command whose connection dropped before the server had it
    /// (previews).
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_unsure(&mut self, cx: &mut Context<Self>) {
        self.fixture_pending("/coin", None, Stage::Failed(Some(UNSURE.into())), cx);
        let Some(place) = self.place() else { return };
        let out = self.outbox.get_mut(&place);
        for p in out.into_iter().flat_map(|out| out.items_mut()) {
            p.draft.unsure = true;
            p.draft.command = Some(Invocation {
                bot: (1 << 52) + 20,
                name: "coin".into(),
                args: Vec::new(),
            });
        }
        cx.notify();
    }

    /// The preview's states: a pending message with a picture, at `stage`.
    pub fn fixture_pending(
        &mut self,
        body: &str,
        picture: Option<(PathBuf, Arc<RenderImage>)>,
        stage: Stage,
        cx: &mut Context<Self>,
    ) {
        let (Some(server), Some(channel)) = (self.server.clone(), self.shown.clone()) else {
            return;
        };
        let files = picture
            .map(|(path, image)| PendingFile {
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                size: 0,
                kind: Some(MediaKind::Image),
                path,
                image: Some(image),
            })
            .into_iter()
            .collect();
        let key = KEY.fetch_add(1, Ordering::Relaxed);
        let out = self.outbox.entry((server, channel)).or_default();
        out.push(
            key,
            ChannelDraft {
                body: body.to_owned(),
                command: None,
                reply: None,
                files,
                voice: None,
                created_at: self
                    .messages
                    .last()
                    .map_or_else(super::super::session::now_ms, |m| m.created_at + 60_000),
                attempt: None,
                sent_as: None,
                unsure: false,
                preview: Default::default(),
            },
        );
        if let Some(p) = out.get_mut(&key) {
            p.stage = stage;
        }
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        self.sync(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn draft(attempt: Option<(u64, u64)>) -> ChannelDraft {
        ChannelDraft {
            body: "hi".into(),
            command: None,
            reply: None,
            files: Vec::new(),
            voice: None,
            created_at: 0,
            attempt,
            sent_as: None,
            unsure: false,
            preview: Default::default(),
        }
    }

    #[test]
    fn a_row_given_up_on_becomes_the_message_the_live_record_says() {
        let mut out: Outbox<u64, ChannelDraft> = Outbox::default();
        out.push(1, draft(None));
        out.start();
        out.get_mut(&1).unwrap().draft.attempt = Some((10, 3));
        let mut sends = BTreeMap::new();
        sends.insert(10, Sending::Confirming);
        follow(&mut out, 1, Some((3, &sends)));
        assert_eq!(out.get(&1).unwrap().stage, Stage::Confirming);
        // No answer in time.
        sends.insert(10, Sending::Failed("No answer.".into()));
        follow(&mut out, 1, Some((3, &sends)));
        assert!(matches!(out.get(&1).unwrap().stage, Stage::Failed(_)));
        // Then its live record: the row is the message, not a Retry.
        sends.insert(10, Sending::Sent(77));
        follow(&mut out, 1, Some((3, &sends)));
        let row = out.get(&1).unwrap();
        assert_eq!(row.stage, Stage::Sent);
        assert_eq!(row.draft.sent_as, Some(77));
    }

    #[test]
    fn a_row_queued_again_is_not_sent_twice_when_word_comes() {
        let mut out: Outbox<u64, ChannelDraft> = Outbox::default();
        out.push(1, draft(Some((11, 3))));
        let mut sends = BTreeMap::new();
        sends.insert(11, Sending::Failed("No answer.".into()));
        // Failed, and Retry pressed before the live record came.
        out.get_mut(&1).unwrap().stage = Stage::Failed(None);
        out.retry(&1);
        follow(&mut out, 1, Some((3, &sends)));
        assert_eq!(out.get(&1).unwrap().stage, Stage::Queued);
        sends.insert(11, Sending::Sent(78));
        follow(&mut out, 1, Some((3, &sends)));
        assert_eq!(out.get(&1).unwrap().stage, Stage::Sent);
        assert!(out.start().is_none(), "nothing left to post");
        // A failed row is not failed again by a dropped connection.
        out.push(2, draft(Some((12, 2))));
        out.get_mut(&2).unwrap().stage = Stage::Failed(Some("Refused.".into()));
        follow(&mut out, 2, Some((3, &BTreeMap::new())));
        assert_eq!(
            out.get(&2).unwrap().stage,
            Stage::Failed(Some("Refused.".into()))
        );
    }
}
