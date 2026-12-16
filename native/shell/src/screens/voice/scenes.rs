//! More fixture states for the preview, one per 1.0.0 reference picture
//! (`reference-100/INDEX.md`): Modes Server and Outage Server, dialogs,
//! panels and menus. Like `fixtures`, no core runs.
use super::{
    fixtures::{ANA, BEN, member, message, server_view, voice_row},
    model::{Ended, Phase, Reconnect},
    screen::{Ask, NewKind, Panel, VoiceScreen},
    session::{EndedAt, Live, VoiceSession, saved},
};
use gpui::{App, AppContext, Entity, Window, point, px};
use invid_core::{
    community::{MediaStats, MemberInfo, Role, Service},
    session::View,
    sidebar::{ChangeResult, ChannelFile, ChannelFiles, Details, FileLimit, FileUploader, Row},
    text::{Attachment, Content, MediaKind},
};
use std::sync::Arc;

pub const CARA: u64 = 3;

/// The states this module adds.
pub const SCENES: &[&str] = &[
    "voice-member-menu",
    "voice-kicked",
    "voice-files",
    "voice-client-info",
    "voice-create-category",
    "voice-category-member",
    "voice-category-folded",
    "voice-channel-info",
    "voice-channel-description",
    "voice-channel-full",
    "voice-log",
    "voice-files-uploading",
    "voice-files-failed",
    "vstate-no-internet",
    "vstate-elsewhere",
    "vstate-password-wrong",
    "vstate-voice-offline",
    "voice-saved-servers",
    "voice-bar-menu",
    "voice-share-popover",
    "voice-sharing",
    "voice-share-from-picker",
    "voice-share-ended",
    "voice-old-server",
    "voice-roles",
    "voice-member-roles",
    "polish-badge-1",
    "polish-badge-2-digits",
    "polish-category-edit",
    "polish-channel-info",
    "polish-reply-file",
    "polish-voice-people",
];

fn text_row(id: &str, category: Option<&str>) -> Row {
    Row::Text {
        id: id.into(),
        name: id.into(),
        details: Details {
            category: category.map(Into::into),
            ..Default::default()
        },
        can_send: true,
    }
}

fn category(id: &str, name: &str, icon: &str) -> Row {
    Row::Category {
        id: id.into(),
        name: name.into(),
        icon: icon.into(),
    }
}

fn admin_role() -> Role {
    Role {
        id: "admin".into(),
        name: "Admin".into(),
        colour: None,
        position: 100,
        permissions: vec!["*".into()],
        mentionable: false,
        hoist: false,
    }
}

/// Makes `me` an Admin of the view, as the references' privilege key did.
fn make_admin(view: &mut View, me: u64) {
    let mut members = (*view.members).clone();
    for m in members.iter_mut().filter(|m| m.id == me) {
        m.admin = true;
        m.roles = vec!["admin".into()];
    }
    view.members = Arc::new(members);
    if !view.community.roles.iter().any(|r| r.id == "admin") {
        view.community.roles.push(admin_role());
    }
    let s = &mut view.board.standing;
    s.me = me;
    s.admin = true;
    s.permissions = vec!["*".into()];
    s.roles = vec!["admin".into()];
    s.positions = view
        .community
        .roles
        .iter()
        .map(|r| (r.id.clone(), r.position))
        .collect();
    view.text.can_manage = true;
    view.text.can_create = true;
}

/// Modes Server (90 to 107): text channels, voice channels and three
/// categories; ana and ben in Lobby.
fn modes_view(me: u64) -> View {
    let mut view = server_view();
    let mut duo = voice_row("duo", "Duo", false);
    if let Row::Voice { details, .. } = &mut duo {
        details.user_limit = 1;
    }
    let mut lore = text_row("lore", None);
    if let Row::Text { details, .. } = &mut lore {
        details.description = "House rules: be kind.\nWiki: https://wiki.example.com/raids (read it).\nMap\nhttps://pictures.example.com/map.png\njavascript:alert(1)".into();
    }
    view.channels = Arc::new(vec![
        text_row("strats", None),
        text_row("old-news", None),
        text_row("order-a", None),
        text_row("order-b", None),
        text_row("order-c", None),
        lore,
        text_row("files-room", None),
        voice_row("lobby", "Lobby", true),
        voice_row("gaming", "Gaming", false),
        voice_row("order-v", "order-v", false),
        duo,
        category("raids", "Raids", "emoji_events"),
        text_row("raid-chat", Some("raids")),
        category("scrims", "Scrim nights", "sports_esports"),
        text_row("scrim-chat", Some("scrims")),
        category("zone", "Drag zone", "folder"),
        text_row("zoned", Some("zone")),
        text_row("other-z", Some("zone")),
    ]);
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
    ]);
    view.community.server.name = "Modes Server".into();
    view.community.server.id = "modes".into();
    view.text.messages = Arc::new(Vec::new());
    view.board.standing.me = me;
    view.voice.speaking = vec![ANA, BEN];
    view
}

/// Outage Server (the vstate set): one voice channel, ana alone.
fn outage_view() -> View {
    let mut view = server_view();
    view.community.server.name = "Outage Server".into();
    view.community.server.id = "outage".into();
    view.members = Arc::new(vec![member(ANA, "ana", Some("lobby"))]);
    view.board.standing.me = ANA;
    view.text.messages = Arc::new(Vec::new());
    view
}

/// Polish Server: the members fixture with log-other and users-other, and
/// the Iconic category.
fn polish_view(me: u64) -> View {
    let mut view = super::fixtures::members_view();
    view.channels = Arc::new(vec![
        text_row("log-other", None),
        text_row("users-other", None),
        voice_row("lobby", "Lobby", true),
        voice_row("gaming", "Gaming", false),
        category("iconic", "Iconic", "emoji_events"),
        text_row("iconic-chat", Some("iconic")),
    ]);
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
    ]);
    view.board.standing.me = me;
    if me == ANA {
        make_admin(&mut view, ANA);
    } else {
        view.board.standing.admin = false;
        view.board.standing.permissions = Vec::new();
    }
    view
}

fn live(view: View, phase: Option<Phase>) -> Live {
    Live {
        index: 0,
        phase,
        view: Some(view),
        remote: None,
        opened: true,
        land: false,
    }
}

fn outage_ended(why: Ended) -> EndedAt {
    EndedAt {
        index: 0,
        name: "Outage Server".into(),
        address: "127.0.0.1:37589".into(),
        why,
    }
}

fn file(name: &str, size: u64, by: (u64, &str)) -> ChannelFile {
    ChannelFile {
        id: format!("f-{name}"),
        channel_id: "lobby".into(),
        name: name.into(),
        size,
        uploader: FileUploader {
            id: by.0,
            username: by.1.into(),
        },
        meta: serde_json::Value::Null,
        created_at: super::session::now_ms() - 120_000,
    }
}

fn files(view: &mut View, list: Vec<ChannelFile>) {
    view.voice.channel_change = Some(ChangeResult {
        ticket: 0,
        error: None,
        files: Some(ChannelFiles {
            files: list,
            limit: FileLimit {
                max_bytes: Some(1_048_576.),
                enabled: true,
            },
        }),
    });
}

/// The session for a scene, or None for a state this module does not add.
pub fn session(state: &str, cx: &mut App) -> Option<Entity<VoiceSession>> {
    let fns = || {
        vec![
            saved("Friday Night Squad", "127.0.0.1:44531"),
            saved("Study Hall", "203.0.113.10:4443"),
        ]
    };
    let modes = || {
        vec![
            saved("Modes Server", "127.0.0.1:37153"),
            saved("Old Haunt", "127.0.0.1:9"),
        ]
    };
    let outage = || vec![saved("Outage Server", "127.0.0.1:37589")];
    let (saved, live_now, ended) = match state {
        "voice-member-menu" | "voice-client-info" | "voice-files" => {
            let mut view = server_view();
            if state == "voice-files" {
                // Ana, not an admin: ben's file has no Delete.
                view.board.standing.me = ANA;
            } else {
                make_admin(&mut view, ANA);
            }
            if state == "voice-member-menu" {
                // Ana had server-muted ben and asked where he went.
                let mut members = (*view.members).clone();
                for m in members.iter_mut().filter(|m| m.id == BEN) {
                    m.server_muted = true;
                }
                view.members = Arc::new(members);
                view.channels = Arc::new(vec![
                    voice_row("lobby", "Lobby", true),
                    voice_row("gaming", "Gaming", false),
                    voice_row("raid-night", "Raid night", false),
                ]);
                let mut messages = (*view.text.messages).clone();
                let mut asked = message(12, (ANA, "ana"), "where did you go", 0, false);
                asked.mine = true;
                messages.push(asked);
                view.text.messages = Arc::new(messages);
            }
            if state == "voice-files" {
                files(
                    &mut view,
                    vec![file("tuesday demo.txt", 8_500, (BEN, "ben"))],
                );
            }
            if state == "voice-client-info" {
                view.community.info = Some(MemberInfo {
                    id: BEN,
                    username: "ben".into(),
                    admin: false,
                    channel_id: Some("lobby".into()),
                    connected_ms: 8_000,
                    idle_ms: 0,
                    ping: Some(0),
                    devices: Some(1),
                    stats: Some(MediaStats {
                        bytes_sent: 155_648,
                        bytes_received: 188_416,
                        rate_sent: 17_700.,
                        rate_received: 17_700.,
                        loss_sent: 0.,
                        loss_received: 0.,
                        voice_bitrate: 64_000,
                    }),
                });
                view.community.security.code = Some((
                    BEN,
                    Some("28933 39339 86804 17501 63824 87393 85951 02741".into()),
                    invid_core::community::KeyTrust::Unverified,
                ));
            }
            (fns(), Some(live(view, None)), None)
        }
        "voice-kicked" => (
            fns(),
            None,
            Some(EndedAt {
                index: 0,
                name: "Friday Night Squad".into(),
                address: "127.0.0.1:44531".into(),
                why: Ended::Kicked("afk".into()),
            }),
        ),
        "voice-create-category"
        | "voice-category-folded"
        | "voice-channel-info"
        | "voice-log"
        | "voice-saved-servers"
        | "voice-share-ended"
        | "voice-old-server"
        | "voice-roles"
        | "voice-member-roles" => {
            let mut view = if state.ends_with("roles") {
                // Friday Night Squad, with cara in Lobby too.
                let mut view = server_view();
                let mut members = (*view.members).clone();
                members.push(member(CARA, "cara", Some("lobby")));
                view.members = Arc::new(members);
                view
            } else {
                modes_view(ANA)
            };
            make_admin(&mut view, ANA);
            if state == "voice-log" {
                view.members = Arc::new(vec![member(ANA, "ana", Some("lobby"))]);
                let mut entries = std::collections::VecDeque::new();
                let lines = [
                    (invid_core::moderation::LogKind::People, "ben joined Lobby"),
                    (
                        invid_core::moderation::LogKind::Moves,
                        "ben moved to Gaming",
                    ),
                    (invid_core::moderation::LogKind::Status, "ben is away"),
                    (
                        invid_core::moderation::LogKind::Files,
                        "Files changed in files-room",
                    ),
                    (invid_core::moderation::LogKind::People, "ben disconnected"),
                ];
                for (seq, (kind, text)) in lines.into_iter().enumerate() {
                    entries.push_back(invid_core::moderation::LogEntry {
                        seq: seq as u64 + 1,
                        at: super::session::now_ms(),
                        kind,
                        text: text.into(),
                    });
                }
                view.board.log.entries = Arc::new(entries);
            }
            if state == "voice-old-server" {
                // A server from before categories, channel descriptions and
                // limits: its channels in one list.
                view.community.server.features = vec!["members.list".into()];
                view.channels = Arc::new(
                    [
                        "raid-chat",
                        "strats",
                        "scrim-chat",
                        "old-news",
                        "order-a",
                        "order-b",
                        "order-c",
                        "zoned",
                        "other-z",
                        "lore",
                        "files-room",
                    ]
                    .iter()
                    .map(|id| text_row(id, None))
                    .chain([
                        voice_row("lobby", "Lobby", true),
                        voice_row("gaming", "Gaming", false),
                        voice_row("order-v", "order-v", false),
                        voice_row("duo", "Duo", false),
                    ])
                    .collect(),
                );
            }
            if matches!(state, "voice-roles" | "voice-member-roles") {
                let role = |id: &str, name: &str, colour: Option<&str>, position, hoist| Role {
                    id: id.into(),
                    name: name.into(),
                    colour: colour.map(Into::into),
                    position,
                    permissions: Vec::new(),
                    mentionable: false,
                    hoist,
                };
                view.community.roles = vec![
                    role("everyone", "everyone", None, 0, false),
                    role("moderator", "Moderator", Some("#46a758"), 2, true),
                    admin_role(),
                ];
                if state == "voice-roles" {
                    view.community
                        .roles
                        .push(role("regular", "Regular", None, 1, false));
                }
                make_admin(&mut view, ANA);
                let mut members = (*view.members).clone();
                for m in members.iter_mut().filter(|m| m.id == BEN) {
                    m.roles = vec!["moderator".into()];
                }
                view.members = Arc::new(members);
            }
            let saved = if state == "voice-saved-servers" {
                modes()
            } else {
                fns()
            };
            (saved, Some(live(view, None)), None)
        }
        "voice-category-member" => {
            let mut view = modes_view(BEN);
            view.channels = Arc::new(vec![
                voice_row("lobby", "Lobby", true),
                voice_row("gaming", "Gaming", false),
                category("raids", "Raids", "emoji_events"),
                text_row("raid-chat", Some("raids")),
            ]);
            (modes(), Some(live(view, None)), None)
        }
        "voice-channel-description" => {
            let mut view = modes_view(BEN);
            view.text.channel = Some("lore".into());
            (modes(), Some(live(view, None)), None)
        }
        "voice-channel-full" => {
            let mut view = modes_view(CARA);
            view.members = Arc::new(vec![
                member(ANA, "ana", Some("lobby")),
                member(CARA, "cara", Some("lobby")),
                member(BEN, "ben", Some("duo")),
            ]);
            view.text.channel = Some("duo".into());
            view.voice.channel = Some("lobby".into());
            (modes(), Some(live(view, None)), None)
        }
        "voice-files-uploading" | "voice-files-failed" => {
            let mut view = modes_view(BEN);
            let list = if state == "voice-files-failed" {
                vec![file("notes.txt", 1_300, (BEN, "ben"))]
            } else {
                Vec::new()
            };
            files(&mut view, list);
            (modes(), Some(live(view, None)), None)
        }
        "vstate-no-internet" => (
            outage(),
            Some(live(
                outage_view(),
                Some(Phase::Reconnecting(Reconnect {
                    attempt: 1,
                    trying: false,
                    offline: true,
                    restarting: None,
                    rejoin: Some("Lobby".into()),
                })),
            )),
            None,
        ),
        "vstate-elsewhere" => (outage(), None, Some(outage_ended(Ended::Replaced))),
        "vstate-password-wrong" => (
            outage(),
            None,
            Some(outage_ended(Ended::Password { wrong: true })),
        ),
        "vstate-voice-offline" => {
            let mut view = outage_view();
            view.community.service = Service::Stopped;
            view.members = Arc::new(vec![member(ANA, "ana", None)]);
            view.voice.channel = None;
            view.voice.speaking = Vec::new();
            let mut waiting = message(30, (ANA, "ana"), "", 1, false);
            waiting.content = Content::Waiting;
            view.text.messages = Arc::new(vec![waiting]);
            (outage(), Some(live(view, None)), None)
        }
        "voice-bar-menu" | "voice-share-popover" | "voice-sharing" | "voice-share-from-picker" => {
            let mut view = modes_view(BEN);
            if state == "voice-sharing" {
                view.voice.share.local = invid_core::share::Local::Sharing {
                    name: "Your screen".into(),
                    audio: false,
                };
                view.voice.share.sharers = vec![BEN];
            }
            if state == "voice-share-from-picker" {
                view.voice.share.sharers = vec![ANA];
                view.voice.share.watching = Some(ANA);
            }
            (modes(), Some(live(view, None)), None)
        }
        "polish-badge-1"
        | "polish-badge-2-digits"
        | "polish-category-edit"
        | "polish-channel-info"
        | "polish-voice-people" => {
            let mut view = polish_view(ANA);
            if state.starts_with("polish-badge") {
                view.text.channel = Some("log-other".into());
                view.text.messages = Arc::new(Vec::new());
                let unseen = if state == "polish-badge-1" { 1 } else { 10 };
                let mut entries = std::collections::VecDeque::new();
                for seq in 1..=unseen {
                    entries.push_back(invid_core::moderation::LogEntry {
                        seq,
                        at: super::session::now_ms(),
                        kind: invid_core::moderation::LogKind::People,
                        text: "ben joined Lobby".into(),
                    });
                }
                view.board.log.entries = Arc::new(entries);
            }
            (modes(), Some(live(view, None)), None)
        }
        "polish-reply-file" => {
            let mut view = polish_view(BEN);
            view.channels = Arc::new(vec![
                voice_row("lobby", "Lobby", true),
                voice_row("gaming", "Gaming", false),
            ]);
            let mut sound = message(
                20,
                (ANA, "ana"),
                "look at this picture with a very long caption that goes on and on and on so the reply line has to cut it short somewhere before the end of the row, surely, at this width",
                3,
                false,
            );
            sound.mine = false;
            sound.attachments = vec![Attachment {
                kind: MediaKind::Audio,
                mime: "audio/wav".into(),
                size: 48,
                name: "beep.wav".into(),
            }];
            if let Content::Text { attachments, .. } = &mut sound.content {
                *attachments = 1;
            }
            let mut reply = message(21, (BEN, "ben"), "nice one", 2, false);
            reply.reply_to = Some(20);
            reply.quote = Some(String::new());
            view.text.messages = Arc::new(vec![sound, reply]);
            (modes(), Some(live(view, None)), None)
        }
        _ => return None,
    };
    let entity = cx.new(|cx| VoiceSession::fixture(saved, live_now, ended, cx));
    Some(entity)
}

/// Opens what a scene shows over the screen: a dialog, panel or menu.
pub fn arrange(state: &str, screen: &Entity<VoiceScreen>, window: &mut Window, cx: &mut App) {
    use crate::ui::toast::{self, Toast};
    screen.update(cx, |s, cx| match state {
        "voice-member-menu" => s.member_menu(BEN, false, point(px(161.), px(325.)), window, cx),
        "voice-kicked" => toast::show(Toast::info("You were moved", "ana moved you to Lobby."), cx),
        "voice-files" => {
            s.open_ask(Ask::Files("lobby".into()), window, cx);
            toast::show(Toast::done("Downloaded tuesday demo.txt", ""), cx);
        }
        "voice-client-info" => {
            s.open_ask(Ask::Info(BEN), window, cx);
            toast::show(Toast::done("Downloaded tuesday demo.txt", ""), cx);
        }
        "voice-create-category" => {
            s.open_ask(Ask::NewChannel(NewKind::Category, None), window, cx);
            if let Some(form) = s.channel_form.as_mut() {
                form.icon = "emoji_events";
                form.name.update(cx, |f, cx| f.set_value("Raids", cx));
            }
            window.blur(cx);
            toast::show(
                Toast::info("You're an admin", "You can now manage Modes Server."),
                cx,
            );
        }
        "voice-category-folded" => {
            s.collapsed = vec!["raids".into()];
            s.session
                .read(cx)
                .send(invid_core::voice::Command::OpenText("strats".into()));
            toast::show(
                Toast::info("You're an admin", "You can now manage Modes Server."),
                cx,
            );
        }
        "voice-channel-info" | "voice-channel-description" | "polish-channel-info" => {
            s.chat().update(cx, |c, cx| c.open_panel(Panel::Info, cx));
        }
        "voice-channel-full" => toast::show(
            Toast::danger("Couldn't join the channel", "This channel is full."),
            cx,
        ),
        "voice-log" => s.chat().update(cx, |c, cx| {
            use invid_core::moderation::LogKind;
            c.open_panel(Panel::Log, cx);
            c.log_prefs.hidden = vec![LogKind::People, LogKind::Status];
            c.log_menu = true;
        }),
        "voice-files-uploading" | "voice-files-failed" => {
            s.open_ask(Ask::Files("files-room".into()), window, cx);
            let upload = |key, name: &str, size, failure: Option<super::files::Failure>| {
                super::files::Upload {
                    key,
                    channel: "files-room".into(),
                    path: std::path::PathBuf::from(name),
                    name: name.into(),
                    size,
                    failure,
                }
            };
            if state == "voice-files-uploading" {
                s.uploads = vec![upload(1, "notes.txt", 1_300, None)];
            } else {
                let limit = FileLimit {
                    max_bytes: Some(1_048_576.),
                    enabled: true,
                };
                s.uploads = vec![
                    upload(
                        1,
                        "replay.bin",
                        2_097_152,
                        super::files::refusal(2_097_152, &limit),
                    ),
                    upload(2, "blank.txt", 0, super::files::refusal(0, &limit)),
                ];
                toast::show(
                    Toast::done("Uploaded notes.txt", "It's in this channel's files."),
                    cx,
                );
            }
        }
        "voice-saved-servers" => s.switcher = true,
        "voice-bar-menu" => s.bar().update(cx, |b, cx| b.open_menu(cx)),
        "voice-share-popover" | "voice-sharing" => {
            s.bar().update(cx, |b, cx| b.open_share(window, cx))
        }
        "voice-share-ended" => toast::show(
            Toast::info(
                "Screen share ended",
                "The screen or window is no longer available.",
            ),
            cx,
        ),
        "voice-old-server" => s.open_ask(Ask::Channel("lobby".into()), window, cx),
        "voice-roles" => {
            s.open_ask(Ask::Roles, window, cx);
            toast::show(
                Toast::info("You're an admin", "You can now manage Friday Night Squad."),
                cx,
            );
        }
        "voice-member-roles" => {
            s.open_ask(Ask::MemberRoles(BEN), window, cx);
            toast::show(
                Toast::info("You're an admin", "You can now manage Friday Night Squad."),
                cx,
            );
        }
        "polish-category-edit" => s.open_ask(Ask::Category("iconic".into()), window, cx),
        _ => {}
    });
}
