//! Fixture data matching the 1.0.0 reference screenshots (ana and ben on
//! Friday Night Squad), for the preview and tests. No core runs.
use super::{
    model::{Ended, Phase, Reconnect},
    session::{EndedAt, Live, Saved, VoiceSession, saved},
};
use gpui::{App, AppContext, Entity};
use invid_core::{
    community::{Community, KnownMember, Quality, Role, ServerInfo, Service},
    moderation::{Board, LogEntry, LogKind, ServerLog, Standing},
    session::{Member, View},
    sidebar::{Details, Row},
    text::{Attachment, Content, MediaKind, Message, TextView},
    voice::Voice,
};
use std::{collections::VecDeque, sync::Arc};

pub const ANA: u64 = 1;
pub const BEN: u64 = 2;
pub const EVE: u64 = 5;

pub fn member(id: u64, name: &str, channel: Option<&str>) -> Member {
    Member {
        id,
        username: name.into(),
        devices: 1,
        muted: false,
        deafened: false,
        server_muted: false,
        away: false,
        admin: false,
        channel_id: channel.map(Into::into),
        roles: Vec::new(),
        avatar: None,
        away_message: String::new(),
        nickname: None,
        status: None,
        timeout_until: None,
        caps: Vec::new(),
        recording: false,
        priority: false,
        kind: Default::default(),
    }
}

pub fn voice_row(id: &str, name: &str, default: bool) -> Row {
    Row::Voice {
        id: id.into(),
        name: name.into(),
        details: Details {
            is_default: default,
            topic: if default {
                "Everyone lands here.".into()
            } else {
                String::new()
            },
            screenshare: true,
            bitrate: 64_000,
            ..Default::default()
        },
        can_connect: true,
        can_speak: true,
    }
}

pub fn message(
    id: u64,
    author: (u64, &str),
    body: &str,
    minutes_before: u64,
    edited: bool,
) -> Message {
    // The references were taken at 7:55 AM (UTC, as captures run).
    let now = super::session::now_ms();
    let at = now - now % 86_400_000 + (7 * 60 + 55) * 60_000;
    Message {
        id,
        author: author.1.into(),
        author_id: author.0,
        author_avatar: None,
        created_at: at - minutes_before * 60_000,
        edited,
        mine: author.0 == BEN,
        reply_to: None,
        quote: None,
        filenames: Vec::new(),
        pinned: false,
        reactions: Vec::new(),
        reactors: Vec::new(),
        attachments: Vec::new(),
        content: Content::Text {
            body: body.into(),
            verified: true,
            attachments: 0,
        },
        poll: None,
        preview: None,
        ..Message::default()
    }
}

/// 21-voice-server.png: in Lobby with ana, two log entries unseen.
pub fn server_view() -> View {
    let channels = vec![
        voice_row("lobby", "Lobby", true),
        voice_row("gaming", "Gaming", false),
    ];
    let members = vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
    ];
    let mut community = Community {
        server: ServerInfo {
            id: "fns".into(),
            name: "Friday Night Squad".into(),
            version: "1.0.0".into(),
            name_colour: None,
            features: vec![
                "members.list".into(),
                "member.leave".into(),
                "categories".into(),
            ],
            address: None,
            icon: None,
        },
        service: Service::Running,
        roles: vec![Role {
            id: "everyone".into(),
            name: "everyone".into(),
            colour: None,
            position: 0,
            permissions: Vec::new(),
            mentionable: false,
            hoist: false,
        }],
        ..Default::default()
    };
    community.quality.insert(
        ANA,
        Quality {
            ping: Some(24),
            loss: Some(0.),
        },
    );
    let voice = Voice {
        channel: Some("lobby".into()),
        secured: true,
        speaking: vec![ANA, BEN],
        ..Default::default()
    };
    let text = TextView {
        channel: Some("lobby".into()),
        messages: Arc::new(vec![
            message(10, (ANA, "ana"), "anyone up for a scrim at 8?", 0, true),
            message(11, (BEN, "ben"), "in 5", 0, false),
        ]),
        can_attach: true,
        can_react: true,
        write_ok: true,
        ..Default::default()
    };
    let mut entries = VecDeque::new();
    for (seq, who) in [(1, (ANA, "ana")), (2, (BEN, "ben"))] {
        entries.push_back(log_entry(
            seq,
            LogKind::Moves,
            "swap_horiz",
            Some(who),
            "joined Lobby",
        ));
    }
    let board = Board {
        standing: Standing {
            me: BEN,
            ..Default::default()
        },
        log: ServerLog {
            source: 1,
            entries: Arc::new(entries),
        },
        ..Default::default()
    };
    View {
        channels: Arc::new(channels),
        members: Arc::new(members),
        voice,
        text: Box::new(text),
        board: Box::new(board),
        community: Box::new(community),
    }
}

/// Study Hall, connected beside Friday Night Squad: ben is there too, but
/// in no voice channel of it. Its ids are the other server's.
pub fn study_view() -> View {
    use super::scenes::CARA;
    let mut view = server_view();
    let server = &mut view.community.server;
    (server.id, server.name) = ("study".into(), "Study Hall".into());
    view.channels = Arc::new(vec![
        voice_row("lobby", "Quiet room", true),
        voice_row("gaming", "Group work", false),
    ]);
    view.members = Arc::new(vec![
        member(ANA, "wren", Some("lobby")),
        member(BEN, "ben", None),
        member(CARA, "cara", Some("lobby")),
    ]);
    view.voice = Voice {
        connection: 2,
        ..Default::default()
    };
    view.text.messages = Arc::new(vec![
        message(10, (ANA, "wren"), "notes from today are up", 9, false),
        message(11, (CARA, "cara"), "thanks! reading them now", 6, false),
    ]);
    view.board.log = ServerLog {
        source: 2,
        entries: Default::default(),
    };
    view
}

/// The overlay's channel: ben (this person) and ana talking, cara muted,
/// dana deafened, gus muted by an admin; eli elsewhere and fay in none.
pub fn overlay_view() -> View {
    let mut view = server_view();
    let mut members = vec![
        member(ANA, "ana", Some("lobby")),
        member(5, "eli", Some("gaming")),
        member(BEN, "ben", Some("lobby")),
        member(3, "cara", Some("lobby")),
        member(4, "dana", Some("lobby")),
        member(6, "fay", None),
        member(7, "gus", Some("lobby")),
    ];
    members[3].muted = true;
    members[4].muted = true;
    members[4].deafened = true;
    members[6].server_muted = true;
    view.members = Arc::new(members);
    view.board.standing.me = BEN;
    view.voice.channel = Some("lobby".into());
    view.voice.speaking = vec![ANA];
    view.voice.talking = true;
    view
}

/// A session in [`overlay_view`] with the overlay set to `overlay`.
pub fn overlay_session(
    overlay: invid_core::voice_settings::Overlay,
    cx: &mut App,
) -> Entity<VoiceSession> {
    let live = live(Some(overlay_view()), None);
    let saved = vec![saved("Friday Night Squad", "127.0.0.1:44531")];
    cx.new(|cx| {
        let mut session = VoiceSession::fixture(saved, Some(live), None, cx);
        session.overlay = overlay;
        session
    })
}

/// polish-members.png: ana (admin) with eve in Lobby, dana not in a
/// channel, ben and fay offline; a sound file and two replies to ana.
pub fn members_view() -> View {
    const DANA: u64 = 4;
    const FAY: u64 = 6;
    let mut view = server_view();
    let mut text = Row::Text {
        id: "log-other".into(),
        name: "log-other".into(),
        details: Details::default(),
        can_send: true,
    };
    if let Row::Text { details, .. } = &mut text {
        details.category = None;
    }
    view.channels = Arc::new(vec![
        text,
        voice_row("lobby", "Lobby", true),
        voice_row("gaming", "Gaming", false),
    ]);
    let mut ana = member(ANA, "ana", Some("lobby"));
    ana.admin = true;
    ana.roles = vec!["admin".into()];
    view.members = Arc::new(vec![
        ana,
        member(EVE, "eve", Some("lobby")),
        member(DANA, "dana", None),
    ]);
    view.community.server.name = "Polish Server".into();
    view.community.roles.push(Role {
        id: "admin".into(),
        name: "Admin".into(),
        colour: None,
        position: 100,
        permissions: Vec::new(),
        mentionable: false,
        hoist: false,
    });
    let known = |user_id, name: &str, roles: &[&str], seen: Option<u64>| KnownMember {
        user_id,
        name: name.into(),
        nickname: None,
        role_ids: roles.iter().map(|r| r.to_string()).collect(),
        last_seen: seen,
        timeout_until: None,
        kind: Default::default(),
    };
    let now = super::session::now_ms();
    view.community.known = Some(vec![
        known(ANA, "ana", &["admin"], None),
        known(BEN, "ben", &[], Some(now - 20_000)),
        known(DANA, "dana", &[], None),
        known(EVE, "eve", &[], None),
        known(FAY, "fay", &[], Some(now - 30_000)),
    ]);
    for q in [EVE, DANA] {
        view.community.quality.insert(
            q,
            Quality {
                ping: Some(30),
                loss: Some(0.),
            },
        );
    }
    view.voice.speaking = vec![ANA];
    view.board.standing.me = ANA;
    view.board.standing.admin = true;
    view.board.standing.permissions = vec!["*".into()];
    let mut messages = reply_messages(true);
    for m in &mut messages {
        m.mine = m.author_id == ANA;
    }
    view.text.messages = Arc::new(messages);
    view
}

/// What a reply says of the original.
fn quoted(words: &str) -> invid_core::text::Quote {
    invid_core::text::Quote {
        words: words.into(),
        ..Default::default()
    }
}

/// Polish Server's chat at 7:48 AM: ana's caption with a picture, then the
/// sound on its own; ben replies to the picture and, with `second`, to the
/// sound.
pub fn reply_messages(second: bool) -> Vec<Message> {
    let caption = "look at this picture with a very long caption that goes on and on and on so the reply line has to cut it short somewhere before the end of the row, surely, at this width";
    let mut picture = message(20, (ANA, "ana"), caption, 7, false);
    picture.attachments = vec![Attachment {
        kind: MediaKind::Image,
        mime: "image/png".into(),
        size: 68,
        name: "dot.png".into(),
        voice: None,
    }];
    if let Content::Text { attachments, .. } = &mut picture.content {
        *attachments = 1;
    }
    let mut sound = message(21, (ANA, "ana"), "", 7, false);
    sound.attachments = vec![Attachment {
        kind: MediaKind::Audio,
        mime: "audio/wav".into(),
        size: 48,
        name: "beep.wav".into(),
        voice: None,
    }];
    if let Content::Text { attachments, .. } = &mut sound.content {
        *attachments = 1;
    }
    let mut first = message(22, (BEN, "ben"), "nice one", 7, false);
    first.reply_to = Some(20);
    first.quote = Some(quoted(caption));
    let mut out = vec![picture, sound, first];
    if second {
        let mut next = message(23, (BEN, "ben"), "and the sound", 7, false);
        next.reply_to = Some(21);
        next.quote = Some(quoted(""));
        out.push(next);
    }
    out
}

fn servers() -> Vec<Saved> {
    vec![
        saved("Friday Night Squad", "voice.fns.gg"),
        saved("Study Hall", "203.0.113.10:4443"),
    ]
}

fn live(view: Option<View>, phase: Option<Phase>) -> Live {
    Live::fixture(view, phase)
}

/// The session for a named voice state.
pub fn session(state: &str, cx: &mut App) -> Entity<VoiceSession> {
    if let Some(scene) = super::scenes::session(state, cx) {
        return scene;
    }
    if RAIL_STATES.contains(&state) {
        return cx.new(|cx| rail_session(state, cx));
    }
    let (saved, live_now, ended) = match state {
        "voice-empty" => (Vec::new(), None, None),
        "voice-connect" => (Vec::new(), None, None),
        "voice-connect-password" => (servers(), None, None),
        "voice-saved" => (servers(), None, None),
        "voice-bookmarks"
        | "voice-bookmarks-icons"
        | "voice-bookmarks-conflict"
        | "voice-bookmarks-password"
        | "voice-bookmarks-password-refused" => {
            (bookmarked(), Some(live(Some(server_view()), None)), None)
        }
        "voice-bookmarks-empty" => (Vec::new(), None, None),
        "voice-channel-menu" => {
            // Gaming has two unread messages, so Mark as read is on.
            let mut view = server_view();
            let mut badges = std::collections::HashMap::new();
            badges.insert(
                "gaming".to_owned(),
                invid_core::text::Badge {
                    unread: 2,
                    ..Default::default()
                },
            );
            view.text.badges = Arc::new(badges);
            (servers(), Some(live(Some(view), None)), None)
        }
        "voice-server" => (servers(), Some(live(Some(server_view()), None)), None),
        "voice-bar-muted"
        | "voice-bar-muted-hover"
        | "voice-bar-deafened"
        | "voice-bar-both"
        | "voice-bar-admin-muted" => {
            // The voice bar's mute and deafen, as ben in Lobby.
            let mut view = server_view();
            let (muted, deafened, admin) = match state {
                "voice-bar-deafened" => (false, true, false),
                "voice-bar-both" => (true, true, false),
                "voice-bar-admin-muted" => (false, false, true),
                _ => (true, false, false),
            };
            view.voice.muted = muted;
            view.voice.deafened = deafened;
            view.voice.server_muted = admin;
            view.voice.speaking.retain(|id| *id != BEN);
            let mut members = (*view.members).clone();
            for m in members.iter_mut().filter(|m| m.id == BEN) {
                (m.muted, m.deafened, m.server_muted) = (muted, deafened, admin);
            }
            view.members = Arc::new(members);
            (servers(), Some(live(Some(view), None)), None)
        }
        "voice-members" => {
            let mut view = members_view();
            super::scenes::log_badge(&mut view, 10);
            (servers(), Some(live(Some(view), None)), None)
        }
        "voice-share" => {
            let mut view = server_view();
            view.voice.share.sharers = vec![BEN];
            view.voice.share.watching = Some(BEN);
            // 22 is ana's own view: ana talking, four log entries unseen.
            view.voice.speaking = vec![ANA];
            view.board.standing.me = ANA;
            // Both show full signal bars.
            view.community.quality.insert(
                BEN,
                Quality {
                    ping: Some(24),
                    loss: Some(0.),
                },
            );
            super::scenes::log_badge(&mut view, 4);
            let mut messages = (*view.text.messages).clone();
            for m in &mut messages {
                m.mine = m.author_id == ANA;
            }
            view.text.messages = Arc::new(messages);
            (servers(), Some(live(Some(view), None)), None)
        }
        "vstate-reconnecting" => (
            outage(),
            Some(live(
                Some(outage_view()),
                Some(Phase::Reconnecting(Reconnect {
                    attempt: 1,
                    trying: false,
                    offline: false,
                    restarting: None,
                    rejoin: Some("Lobby".into()),
                })),
            )),
            None,
        ),
        "vstate-trying" => (
            outage(),
            Some(live(
                Some(outage_view()),
                Some(Phase::Reconnecting(Reconnect {
                    attempt: 3,
                    trying: true,
                    offline: false,
                    restarting: None,
                    rejoin: Some("Lobby".into()),
                })),
            )),
            None,
        ),
        "vstate-restarting" => (
            outage(),
            Some(live(
                Some(outage_view()),
                Some(Phase::Reconnecting(Reconnect {
                    attempt: 1,
                    trying: false,
                    offline: false,
                    restarting: Some("The server is restarting for an update.".into()),
                    rejoin: Some("Lobby".into()),
                })),
            )),
            None,
        ),
        "vstate-gave-up" => (
            outage(),
            None,
            Some(ended(Ended::GaveUp("The connection timed out.".into()))),
        ),
        "vstate-kicked" => (
            outage(),
            None,
            Some(ended(Ended::Kicked("Being rude in Lobby.".into()))),
        ),
        "vstate-banned" => (
            outage(),
            None,
            Some(ended(Ended::Banned("spamming the lobby".into()))),
        ),
        "vstate-password" => (
            outage(),
            None,
            Some(ended(Ended::Password(super::model::Asked::Changed))),
        ),
        "vstate-certificate" => (outage(), None, Some(ended(Ended::Certificate([0xab; 32])))),
        _ => (servers(), Some(live(None, Some(Phase::Connecting))), None),
    };
    let entity = cx.new(|cx| VoiceSession::fixture(saved, live_now, ended, cx));
    if matches!(state, "vstate-reconnecting" | "vstate-restarting") {
        entity.update(cx, |s, _| {
            s.fixture_retry = Some(std::time::Duration::from_millis(1500))
        });
    }
    if state == "voice-connect" {
        entity.update(cx, |s, cx| s.open_connect(None, cx));
    }
    if state == "voice-connect-password" {
        // The server asked for its password, and saving it is ticked.
        entity.update(cx, |s, cx| {
            let address = s.saved[0].address.clone();
            s.open_connect(Some(&address), cx);
            s.ended(&address, invid_core::session::Error::PasswordRequired, cx);
            s.set_save_typed(true, cx);
        });
    }
    if state.starts_with("voice-bookmarks") {
        entity.update(cx, |s, _| {
            s.bookmarks = bookmarks(state);
            if state == "voice-bookmarks-icons" {
                for (kind, i) in [0, 2].into_iter().enumerate() {
                    let address = s.saved[i].address.clone();
                    s.fixture_icon(&address, server_icon(kind));
                }
            }
        });
    }
    entity
}

/// The states of the server rail and All servers.
const RAIL_STATES: [&str; 48] = [
    "voice-look",
    "voice-look-channel",
    "rail",
    "rail-20-bookmarks",
    "rail-lost",
    "browse",
    "browse-checking",
    "browse-problems",
    "browse-empty",
    "browse-no-match",
    "server-menu",
    "server-menu-connected",
    "rail-icons",
    "browse-icons",
    "server-icon",
    "server-icon-empty",
    "server-icon-chosen",
    "server-icon-error",
    "server-settings",
    "server-settings-changed",
    "server-settings-old",
    "server-settings-roles",
    "server-settings-invites",
    "server-settings-bans",
    "server-settings-key",
    "server-settings-moderator",
    "server-settings-webhooks",
    "server-settings-webhooks-off",
    "server-settings-webhooks-channel",
    "server-settings-webhooks-edit",
    "server-settings-webhooks-made",
    "server-settings-webhooks-made-off",
    "server-settings-webhooks-made-local",
    "server-settings-webhooks-made-owner",
    "server-settings-webhooks-blocked",
    "server-settings-webhooks-failed",
    "server-settings-webhooks-empty",
    "server-settings-webhooks-unset",
    "server-settings-webhooks-regenerate",
    "server-settings-webhooks-menu",
    "server-settings-webhooks-bots",
    "server-settings-bots",
    "server-settings-bots-empty",
    "server-settings-bots-token",
    "server-settings-bots-token-shown",
    "server-settings-bots-renew",
    "server-settings-bots-rename",
    "server-settings-bots-failed",
];

/// A made-up server icon in RGBA: 0 is a ring, 1 a diamond, 2 has clear
/// corners, and any other is a cross.
fn icon_pixels(kind: usize, width: u32, height: u32) -> image::RgbaImage {
    let side = width.min(height) as f32;
    image::RgbaImage::from_fn(width, height, |x, y| {
        let (dx, dy) = (
            (x as f32 + 0.5 - width as f32 / 2.) / side,
            (y as f32 + 0.5 - height as f32 / 2.) / side,
        );
        let far = (dx * dx + dy * dy).sqrt();
        let (mark, back) = match kind {
            0 => ((0.2..0.31).contains(&far), [0xd9, 0x5b, 0x1e]),
            1 => (dx.abs() + dy.abs() < 0.28, [0x0f, 0x76, 0x7e]),
            2 => (far < 0.16, [0x7c, 0x4d, 0xd8]),
            _ => (
                dx.abs().min(dy.abs()) < 0.07 && far < 0.3,
                [0x2c, 0x8f, 0x4e],
            ),
        };
        let shade = 1.1 - 0.35 * (y as f32 / height as f32);
        let [r, g, b] = back.map(|c: u8| (f32::from(c) * shade).min(255.) as u8);
        let alpha = if kind == 2 && far > 0.46 { 0 } else { 255 };
        image::Rgba(if mark {
            [250, 250, 250, 255]
        } else {
            [r, g, b, alpha]
        })
    })
}

/// A made-up server icon, as the window draws it.
pub fn server_icon(kind: usize) -> Arc<gpui::RenderImage> {
    let mut pixels = icon_pixels(kind, 256, 256);
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)]))
}

/// One as a PNG file, to choose.
pub fn server_icon_file(kind: usize, width: u32, height: u32) -> Vec<u8> {
    let mut file = std::io::Cursor::new(Vec::new());
    icon_pixels(kind, width, height)
        .write_to(&mut file, image::ImageFormat::Png)
        .expect("a PNG");
    file.into_inner()
}

/// The servers of the design, by address.
pub const COMMS: &str = "voice.invid.au";
pub const CUP: &str = "cup.voice.invid.au";
pub const SCRIMS: &str = "scrims.example.net";
pub const PRACTICE: &str = "203.0.113.24";
pub const HOME: &str = "home.example";
pub const WORK: &str = "work.example";

/// A connected server with these voice channels and the people in them, me
/// being ben where he is in one.
fn place(name: &str, address: &str, channels: &[(&str, &[&str])]) -> Live {
    let mut view = server_view();
    (view.community.server.id, view.community.server.name) = (address.into(), name.into());
    let (mut rows, mut people, mut mine) = (Vec::new(), Vec::new(), None);
    for (i, (channel, who)) in channels.iter().enumerate() {
        rows.push(voice_row(channel, channel, i == 0));
        for person in *who {
            let id = if *person == "ben" {
                mine = Some((*channel).to_owned());
                BEN
            } else {
                100 + people.len() as u64
            };
            people.push(member(id, person, Some(channel)));
        }
    }
    if mine.is_none() {
        people.push(member(BEN, "ben", None));
        view.board.log = Default::default();
    }
    view.voice = Voice {
        channel: mine.clone(),
        secured: mine.is_some(),
        ..Default::default()
    };
    view.community.quality.clear();
    view.text.channel = mine;
    (view.channels, view.members) = (Arc::new(rows), Arc::new(people));
    let mut live = live(Some(view), None);
    live.address = address.into();
    live
}

/// Several servers at once: ben in voice on Invid Comms, two more connected
/// (one with mentions, one with other unread messages), one being won back, one wanting its password, and
/// one that doesn't stay connected.
fn rail_session(state: &str, cx: &mut gpui::Context<VoiceSession>) -> VoiceSession {
    use super::session::checks::Answer;
    use invid_core::{
        bookmark_layout::{Channel, Spot},
        discovery::Failure,
        text::Badge,
    };
    if state == "browse-empty" {
        return VoiceSession::fixture(Vec::new(), None, None, cx);
    }
    let mut list = vec![
        saved("Invid Comms", COMMS),
        saved("Dota 2 Launch Cup", CUP),
        saved("Scrim server", SCRIMS),
        saved("Team practice", PRACTICE),
        saved("Home", HOME),
        saved("Work", WORK),
    ];
    if state == "rail-20-bookmarks" {
        for i in list.len()..super::bookmarks::MAX {
            list.push(saved(&format!("Clan {i}"), &format!("clan{i}.example")));
        }
    }
    let addresses: Vec<String> = list.iter().map(|s| s.address.clone()).collect();
    let mut s = VoiceSession::fixture(list, None, None, cx);
    let layout = &mut s.bookmarks.layout;
    for (name, members) in [
        ("Invid events", &addresses[0..2]),
        ("Teams & scrims", &addresses[2..4]),
        ("Friends", &addresses[4..5]),
    ] {
        let id = layout.add_folder(name).unwrap_or_default();
        for a in members {
            layout.move_bookmark(a, Spot::End(Some(id.clone())), &addresses);
        }
    }
    let channels = |names: &[&str]| -> Vec<Channel> {
        (names.iter())
            .map(|n| Channel {
                id: n.to_lowercase(),
                name: (*n).into(),
            })
            .collect()
    };
    layout.saw(SCRIMS, channels(&["Team A", "Team B"]));
    layout.saw(HOME, channels(&["Lounge", "Quiet corner"]));
    layout.saw(WORK, channels(&["Stand-up"]));
    layout.set_stays(HOME, false);
    if state.starts_with("browse") {
        layout.set_stays(WORK, false);
    }

    let end = |address: &str, name: &str, why, voice: bool| EndedAt {
        name: name.into(),
        address: address.into(),
        why,
        quiet: !voice,
        voice,
    };
    if state == "rail-lost" {
        let why = Ended::GaveUp("The connection timed out.".into());
        s.fixture_ended(end(COMMS, "Invid Comms", why, true));
    } else {
        let mut comms = place(
            "Invid Comms",
            COMMS,
            &[
                ("Lobby", &["ana", "ben"]),
                ("Team A", &["cara", "dev"]),
                ("Casters", &[]),
            ],
        );
        if let Some(view) = &mut comms.view {
            view.board.standing.admin = true;
            view.board.standing.permissions = ["role.manage", "member.ban", "invite.create"]
                .map(String::from)
                .into();
            view.community.server.features.push("invite".into());
        }
        s.fixture_live(comms);
    }
    let mut cup = place(
        "Dota 2 Launch Cup",
        CUP,
        &[
            ("Captains", &["eli", "finn"]),
            ("Match 1", &[]),
            ("Match 2", &[]),
        ],
    );
    if let Some(view) = &mut cup.view {
        let badge = Badge {
            unread: 5,
            mentions: 3,
            ..Default::default()
        };
        view.text.badges = Arc::new([("Match 1".to_owned(), badge)].into());
    }
    s.fixture_live(cup);
    let mut scrims = place("Scrim server", SCRIMS, &[("Team A", &["gus", "hana"])]);
    scrims.phase = Some(Phase::Reconnecting(Reconnect {
        attempt: 2,
        trying: true,
        offline: false,
        restarting: None,
        rejoin: None,
    }));
    s.fixture_live(scrims);
    let why = Ended::Password(super::model::Asked::Needed);
    if state != "browse-problems" {
        s.fixture_ended(end(PRACTICE, "Team practice", why, false));
    }
    if !state.starts_with("browse") {
        let mut work = place("Work", WORK, &[("Stand-up", &["ivy"])]);
        // Unread messages, none of them a mention.
        if let Some(view) = &mut work.view {
            let badge = Badge {
                unread: 4,
                ..Default::default()
            };
            view.text.badges = Arc::new([("Stand-up".to_owned(), badge)].into());
        }
        s.fixture_live(work);
    }
    match state {
        "browse-checking" => {}
        "browse-problems" => {
            s.fixture_check(PRACTICE, Answer::Failed(Failure::Untrusted([1; 32])));
            s.fixture_check(HOME, Answer::Failed(Failure::Changed([2; 32])));
            s.fixture_check(WORK, Answer::Failed(Failure::Timeout));
        }
        _ => {
            s.fixture_check(HOME, Answer::Online { online: 4, of: 10 });
            s.fixture_check(WORK, Answer::Online { online: 0, of: 50 });
        }
    }
    if state == "rail-icons" {
        // In voice, with mentions, lost for good and with unread messages;
        // the two others have none.
        let why = Ended::GaveUp("The connection timed out.".into());
        s.fixture_live_gone(SCRIMS);
        s.fixture_ended(end(SCRIMS, "Scrim server", why, false));
    }
    if matches!(state, "rail-icons" | "browse-icons" | "server-icon") {
        for (kind, address) in [COMMS, CUP, SCRIMS, WORK].into_iter().enumerate() {
            s.fixture_icon(address, server_icon(kind));
        }
    }
    if state.starts_with("server-settings")
        && let Some(view) = s.fixture_view(COMMS)
    {
        super::scenes::settings_view(state, view);
        s.fixture_icon(COMMS, server_icon(0));
    } else if state.starts_with("server-icon-")
        && let Some(view) = s.fixture_view(COMMS)
    {
        let features = &mut view.community.server.features;
        features.push(invid_core::server_icon::FEATURE.into());
    }
    let on_screen = if state.starts_with("voice-look") {
        HOME
    } else {
        COMMS
    };
    s.view_server(on_screen, cx);
    if state == "voice-look-channel" {
        s.want_channel(HOME, "lounge".into(), cx);
    }
    s
}

/// The bookmarks in the design: three folders, one connected, one
/// changed on two devices, one never connected.
fn bookmarked() -> Vec<Saved> {
    vec![
        saved("Invid Comms", "voice.invid.au:9987"),
        saved("Dota 2 Launch Cup", "cup.voice.invid.au:9987"),
        saved("Scrim server", "scrims.example.net:9987"),
        saved("Team practice", "203.0.113.24:9987"),
        saved("Home", "home.example:9987"),
        saved("Work", "work.example:9987"),
    ]
}

fn bookmarks(state: &str) -> super::session::Bookmarks {
    use invid_core::{
        bookmark_layout::{Channel, Layout, Spot},
        bookmarks_sync::{Conflict, Pending, Side},
        discovery::BookmarkInfo,
    };
    if state == "voice-bookmarks-empty" {
        return super::session::Bookmarks {
            signed_in: true,
            account: Some("ben".into()),
            ..Default::default()
        };
    }
    let addresses: Vec<String> = bookmarked().into_iter().map(|s| s.address).collect();
    let mut layout = Layout::default();
    for (name, members) in [
        ("Invid events", &addresses[0..2]),
        ("Teams & scrims", &addresses[2..4]),
        ("Friends", &addresses[4..6]),
    ] {
        let id = layout.add_folder(name).unwrap_or_default();
        for a in members {
            layout.move_bookmark(a, Spot::End(Some(id.clone())), &addresses);
        }
    }
    let lobby = Channel {
        id: "lobby".into(),
        name: "Lobby".into(),
    };
    layout.channels.insert(addresses[0].clone(), lobby.clone());
    layout.saw(
        &addresses[0],
        vec![
            lobby,
            Channel {
                id: "raid-night".into(),
                name: "Raid Night".into(),
            },
        ],
    );
    let selected = if state == "voice-bookmarks-conflict" {
        2
    } else {
        0
    };
    layout.selected = Some(addresses[selected].clone());
    let pins = [
        "4F:A2:91:0C:7E:33:B8:5D:12:E0:6A:C4:9B:21:F7:08:4F:A2:91:0C:7E:33:B8:5D:12:E0:6A:C4:9B:21:F7:08",
        "B1:07:5E:CC:42:9A:13:F6:80:2D:71:E4:5B:0A:96:3F:B1:07:5E:CC:42:9A:13:F6:80:2D:71:E4:5B:0A:96:3F",
        "9D:64:0F:A8:27:C1:5E:B3:4A:E9:02:7B:D6:18:C5:F0:9D:64:0F:A8:27:C1:5E:B3:4A:E9:02:7B:D6:18:C5:F0",
        "",
        "2C:F8:6B:14:D0:93:7A:E5:31:0F:BC:48:69:A2:D7:5E:2C:F8:6B:14:D0:93:7A:E5:31:0F:BC:48:69:A2:D7:5E",
        "E7:3A:C2:59:08:D4:6F:91:BB:25:40:7E:1C:F3:86:A0:E7:3A:C2:59:08:D4:6F:91:BB:25:40:7E:1C:F3:86:A0",
    ];
    let ids = [
        "srv_7c2e91a4d0b8",
        "srv_3a51d0be93f1",
        "srv_e94f2c0761aa",
        "",
        "srv_10b8f6d39c42",
        "srv_c4d27e95a07e",
    ];
    let saved = bookmarked();
    let info = saved
        .iter()
        .enumerate()
        .map(|(i, s)| BookmarkInfo {
            name: s.name.clone(),
            address: s.address.clone(),
            startup: s.startup,
            pin: (!pins[i].is_empty()).then(|| pins[i].to_owned()),
            server_id: (!ids[i].is_empty()).then(|| ids[i].to_owned()),
        })
        .collect();
    let pending = Pending {
        conflicts: vec![Conflict {
            server_id: ids[2].into(),
            here: Some(Side {
                name: "Scrim server".into(),
                host: "scrims.example.net".into(),
                port: 9987,
            }),
            there: Some(Side {
                name: "Scrims (EU)".into(),
                host: "eu.scrims.example.net".into(),
                port: 9987,
            }),
            revision: Some("r2".into()),
        }],
        skipped: 0,
    };
    super::session::Bookmarks {
        layout,
        info,
        pending,
        signed_in: true,
        account: Some("ben".into()),
        passwords: match state {
            "voice-bookmarks-password" | "voice-bookmarks-password-refused" => {
                vec![invid_core::server_password::SavedPassword {
                    address: saved[0].address.clone(),
                    refused: state.ends_with("refused"),
                }]
            }
            _ => Vec::new(),
        },
    }
}

/// The vstate references are of Outage Server, as ana.
fn ended(why: Ended) -> EndedAt {
    EndedAt {
        name: "Outage Server".into(),
        address: "127.0.0.1:37589".into(),
        why,
        quiet: false,
        voice: false,
    }
}

fn outage() -> Vec<Saved> {
    vec![saved("Outage Server", "127.0.0.1:37589")]
}

/// Outage Server's view as ana, for the reconnecting states.
fn outage_view() -> View {
    let mut view = server_view();
    view.community.server.name = "Outage Server".into();
    view.members = Arc::new(vec![member(ANA, "ana", Some("lobby"))]);
    view.board.standing.me = ANA;
    view.text.messages = Arc::new(Vec::new());
    view
}

/// Every voice state the preview can show.
/// Where a capture leaves the pointer, for the states whose reference was
/// taken with it over something (the row a menu was opened from).
/// The voice bar's microphone button at 1440x900.
const MIC_POINTER: (u32, u32) = (197, 818);

pub fn pointer(state: &str) -> Option<(u32, u32)> {
    match state {
        "voice-member-menu" => Some((100, 323)),
        // 97-voice-log-filters had the pointer on Status.
        "voice-log" => Some((1128, 281)),
        // Over the muted microphone.
        "voice-bar-muted-hover" => Some(MIC_POINTER),
        // Over the code of the second message.
        "voice-code-copy" => Some((700, 360)),
        // Over the mark in the header that says the server can read on.
        "voice-webhook-still" => Some((419, 110)),
        _ => None,
    }
}

pub fn states() -> Vec<&'static str> {
    STATES
        .iter()
        .chain(super::scenes::SCENES)
        .copied()
        .collect()
}

/// Watch together in Lobby, ana (this device) and ben watching: ana in
/// control, or ben in `voice-watch-viewer`. Three items wait in the queue,
/// added by ana; in `voice-watch-empty` nothing is left. The scenes (in `scenes`,
/// as is `voice-watch-join`) put it in their view.
pub(super) fn watch_view(state: &str) -> invid_core::watch::View {
    use invid_core::watch::{Item, Session, View};
    let item = |id: &str, media: &str, title: &str, by: u64| Item {
        id: id.into(),
        provider: "youtube".into(),
        media_id: media.into(),
        url: format!("https://www.youtube.com/watch?v={media}"),
        title: title.into(),
        added_by: by,
    };
    let queue = vec![
        item("w2", "aqz-KE-bpKQ", "Big Buck Bunny 60fps 4K", ANA),
        Item {
            id: "w3".into(),
            provider: "soundcloud".into(),
            media_id: "forss/flickermood".into(),
            url: "https://soundcloud.com/forss/flickermood".into(),
            title: "Flickermood by Forss".into(),
            added_by: ANA,
        },
        item(
            "w4",
            "M7lc1UVf-VE",
            "YouTube Developers Live: Embedded Web Player",
            ANA,
        ),
    ];
    let (controller, viewers) = match state {
        "voice-watch-viewer" | "voice-watch-blocked-viewer" | "voice-watch-empty-viewer" => {
            (BEN, vec![BEN, ANA])
        }
        _ => (ANA, vec![ANA, BEN]),
    };
    // Everything played, nothing waiting (G2).
    let empty = state.starts_with("voice-watch-empty");
    View {
        channel: Some("lobby".into()),
        session: Some(Session {
            controller_id: controller,
            viewers,
            current: (!empty).then(|| {
                item(
                    "w1",
                    "M7lc1UVf-VE",
                    "Ranked scrim highlights — week 12",
                    controller,
                )
            }),
            playing: false,
            position_ms: if empty { 0 } else { 83_000 },
            at_ms: 0,
            queue: if empty { Vec::new() } else { queue },
        }),
        can_start: true,
        can_take: false,
        ..Default::default()
    }
}

/// The voice states the preview can show.
pub const STATES: [&str; 80] = [
    "voice-watch",
    "voice-watch-queue",
    "voice-watch-viewer",
    "voice-watch-join",
    "voice-empty",
    "voice-channel-menu",
    "voice-bookmarks",
    "voice-bookmarks-conflict",
    "voice-bookmarks-empty",
    "voice-bookmarks-password",
    "voice-bookmarks-password-refused",
    "voice-connect",
    "voice-connect-password",
    "voice-look",
    "voice-look-channel",
    "rail",
    "rail-20-bookmarks",
    "rail-lost",
    "browse",
    "browse-checking",
    "browse-problems",
    "browse-empty",
    "browse-no-match",
    "browse-icons",
    "rail-icons",
    "server-menu",
    "server-menu-connected",
    "server-icon",
    "server-icon-empty",
    "server-icon-chosen",
    "server-icon-error",
    "server-settings",
    "server-settings-changed",
    "server-settings-old",
    "server-settings-roles",
    "server-settings-invites",
    "server-settings-bans",
    "server-settings-key",
    "server-settings-moderator",
    "server-settings-webhooks",
    "server-settings-webhooks-off",
    "server-settings-webhooks-channel",
    "server-settings-webhooks-edit",
    "server-settings-webhooks-made",
    "server-settings-webhooks-made-off",
    "server-settings-webhooks-made-local",
    "server-settings-webhooks-made-owner",
    "server-settings-webhooks-blocked",
    "server-settings-webhooks-failed",
    "server-settings-webhooks-empty",
    "server-settings-webhooks-unset",
    "server-settings-webhooks-regenerate",
    "server-settings-webhooks-menu",
    "server-settings-webhooks-bots",
    "server-settings-bots",
    "server-settings-bots-empty",
    "server-settings-bots-token",
    "server-settings-bots-token-shown",
    "server-settings-bots-renew",
    "server-settings-bots-rename",
    "server-settings-bots-failed",
    "voice-bookmarks-icons",
    "voice-saved",
    "voice-server",
    "voice-share",
    "voice-members",
    "voice-bar-muted",
    "voice-bar-muted-hover",
    "voice-bar-deafened",
    "voice-bar-both",
    "voice-bar-admin-muted",
    "vstate-connecting",
    "vstate-reconnecting",
    "vstate-trying",
    "vstate-restarting",
    "vstate-gave-up",
    "vstate-kicked",
    "vstate-banned",
    "vstate-password",
    "vstate-certificate",
];

/// A Server log line at 7:48 AM (UTC, as captures run), as the 1.0.0
/// pictures show their log.
/// A Server log with every kind: a drop and reconnect, the server's own
/// lines, and how people went (`member.gone`, `member.moved`).
pub fn server_log() -> VecDeque<LogEntry> {
    use super::scenes::CARA;
    let lines = [
        (LogKind::Server, "link", None, "Connected to Modes Server"),
        (
            LogKind::Moves,
            "swap_horiz",
            Some((ANA, "ana")),
            "joined Lobby",
        ),
        (
            LogKind::People,
            "person_add",
            Some((CARA, "cara")),
            "connected",
        ),
        (
            LogKind::Server,
            "link_off",
            None,
            "Connection to the server lost",
        ),
        (LogKind::Server, "sync", None, "Reconnecting (attempt 3)"),
        (LogKind::Server, "link", None, "Reconnected to Modes Server"),
        (
            LogKind::People,
            "wifi_off",
            Some((CARA, "cara")),
            "lost connection",
        ),
        (
            LogKind::People,
            "person_remove",
            Some((7, "dee")),
            "disconnected",
        ),
        (
            LogKind::People,
            "logout",
            Some((8, "eve")),
            "left the server",
        ),
        (
            LogKind::Moves,
            "swap_horiz",
            Some((BEN, "ben")),
            "was moved to Lobby by ana",
        ),
        (
            LogKind::People,
            "gavel",
            Some((9, "fay")),
            "was kicked by ana: spamming the lobby",
        ),
        (
            LogKind::People,
            "block",
            Some((10, "gil")),
            "was banned by ana",
        ),
        (LogKind::Files, "folder", None, "Files changed in Lobby"),
        (
            LogKind::Server,
            "restart_alt",
            None,
            "The server is restarting",
        ),
    ];
    lines
        .into_iter()
        .enumerate()
        .map(|(seq, (kind, icon, who, text))| log_entry(seq as u64 + 1, kind, icon, who, text))
        .collect()
}

/// The Server log of two earlier connections, days apart.
pub fn kept_log() -> Vec<invid_core::moderation::SavedLine> {
    const HOUR: u64 = 3_600_000;
    let line = |hours_ago: u64, kind, icon, who, text| {
        let mut entry = log_entry(1, kind, icon, who, text);
        entry.at -= hours_ago * HOUR;
        invid_core::moderation::SavedLine {
            entry,
            current: false,
        }
    };
    vec![
        line(
            170,
            LogKind::Server,
            "link",
            None,
            "Connected to Modes Server",
        ),
        line(
            169,
            LogKind::People,
            "person_add",
            Some((BEN, "ben")),
            "connected",
        ),
        line(
            168,
            LogKind::Moves,
            "swap_horiz",
            Some((BEN, "ben")),
            "joined Lobby",
        ),
        line(
            26,
            LogKind::Server,
            "link",
            None,
            "Connected to Modes Server",
        ),
        line(
            25,
            LogKind::People,
            "person_remove",
            Some((7, "dee")),
            "disconnected",
        ),
    ]
}

pub fn log_entry(
    seq: u64,
    kind: LogKind,
    icon: &'static str,
    who: Option<(u64, &str)>,
    text: &str,
) -> LogEntry {
    LogEntry {
        seq,
        // 16 December 2026, 07:48 UTC.
        at: 1_797_407_280_000,
        kind,
        icon,
        who: who.map(|(id, name)| invid_core::moderation::LogWho {
            id,
            name: name.into(),
        }),
        text: text.into(),
    }
}

/// The whole window with the voice screen on a state, for tests that use
/// the keyboard: Tab and Escape are the window's.
#[cfg(test)]
pub fn window<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<super::VoiceScreen>, &'a mut gpui::VisualTestContext) {
    use crate::state::{AppState, Mode, VoiceSignal};
    cx.update(crate::ui::init);
    let session = cx.update(|cx| self::session(name, cx));
    let state = cx.new(|_| AppState {
        signed_in: true,
        mode: Mode::Voice,
        voice: Some(VoiceSignal::Idle),
        ..Default::default()
    });
    let mut screen = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let made = cx.new(|cx| super::VoiceScreen::new(session, window, cx));
        screen = Some(made.clone());
        let messages = cx.new(|_| gpui::EmptyView).into();
        let mut root = crate::root::Root::new(state, messages, None, cx);
        root.set_voice(made.into(), cx);
        root
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
    cx.run_until_parked();
    (screen.expect("the screen"), cx)
}

/// Presses a key and lets it go, which is when a button acts.
#[cfg(test)]
pub fn press(key: &'static str, cx: &mut gpui::VisualTestContext) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
    });
    cx.run_until_parked();
}
