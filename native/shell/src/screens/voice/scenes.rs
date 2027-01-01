//! More fixture states for the preview, one per 1.0.0 reference picture
//! (`reference-100/INDEX.md`): Modes Server and Outage Server, dialogs,
//! panels and menus. Like `fixtures`, no core runs.
use super::{
    fixtures::{ANA, BEN, EVE, member, message, server_view, voice_row},
    model::{Ended, Phase, Reconnect},
    screen::{Ask, NewKind, Panel, VoiceScreen},
    session::{EndedAt, Live, VoiceSession, saved},
};
use crate::theme;
use gpui::{App, AppContext, Entity, Window, point, px};
use invid_core::text::AuthorKind;
use invid_core::{
    community::{MediaStats, MemberInfo, Role, Service},
    session::View,
    sidebar::{ChannelFile, ChannelFiles, Details, FileLimit, FileUploader, Row},
    text::Content,
};
use std::{cell::RefCell, rc::Rc, sync::Arc};

pub const CARA: u64 = 3;
/// The Iconic category's own picture in polish-category-image.
const ICONIC_PICTURE: &str = "/api/category-icons/iconic/1.png";

/// The states this module adds.
pub const SCENES: &[&str] = &[
    "voice-member-menu",
    "voice-kicked",
    "voice-files",
    "voice-client-info",
    // One's own, and someone's with the longest version and system.
    "voice-client-info-self",
    "voice-client-info-long",
    "voice-create-category",
    "voice-audio-mode",
    "voice-category-member",
    "voice-category-folded",
    "voice-channel-info",
    "voice-channel-description",
    "voice-channel-full",
    "voice-log",
    "voice-log-server",
    // Desktop 1.10: lines saved before under their days, the ⋯ menu with
    // Clear saved log, and its question.
    "voice-log-kept",
    "voice-log-kept-menu",
    "voice-log-kept-clear",
    // Desktop 1.10: spelling in the message box, and its right-click menu.
    "voice-spelling",
    "voice-spelling-menu",
    // After desktop 1.11: formatting shown in the message box as it is
    // typed, and with the setting off.
    "voice-composer-formatting",
    "voice-composer-formatting-off",
    // After desktop 1.14: picked mentions in the message box, and the card
    // a mention in a message opens.
    "mention-composer",
    "mention-card",
    "voice-files-uploading",
    "voice-files-finishing",
    "voice-files-queued",
    "voice-files-failed",
    "vstate-no-internet",
    "vstate-elsewhere",
    "vstate-password-wrong",
    "vstate-voice-offline",
    "voice-bar-menu",
    "voice-share-popover",
    "voice-sharing",
    "voice-share-from-picker",
    "voice-share-ended",
    "voice-old-server",
    "voice-roles",
    // A role without a colour: the first swatch's ring is whole.
    "voice-roles-no-colour",
    "voice-member-roles",
    "polish-badge-1",
    "polish-badge-2-digits",
    // No 1.0.0 picture: the "99+" pill, for checking its width.
    "polish-badge-99",
    "polish-category-edit",
    "polish-channel-info",
    "polish-reply-file",
    "polish-voice-people",
    "polish-reply-picture",
    "polish-category-image",
    "polish-drag-line-up",
    "voice-channel-drag",
    "voice-holding-member",
    "voice-share-picker",
    "voice-custom-emoji",
    "voice-emoji-suggestions",
    "voice-stress",
    "voice-stress-scroll",
    "voice-settings-capture",
    "voice-settings-hotkeys",
    // No 1.0.0 pictures yet: the Search and Threads panels.
    "voice-search",
    // The search box's menu: filters, a filter's values, a name typed.
    "voice-search-menu",
    "voice-search-from",
    "voice-search-name",
    // The header's ⋯ menu, on a voice channel not joined.
    "voice-header-menu",
    // Voice is on this person's other device, muted there.
    "voice-elsewhere",
    "voice-search-results",
    "voice-search-matches",
    "voice-pins-captions",
    "voice-threads",
    "voice-threads-open",
    // A thread being read, at a message a search found (after 1.17.0).
    "voice-thread-found",
    "voice-threads-archived",
    "voice-threads-archived-empty",
    // No 1.0.0 pictures: viewer counts, full screen, picture-in-picture
    // and channel passwords (desktop 1.4).
    "share-viewers",
    // A stream's volume, while its tile is pointed at (desktop 1.5.4).
    "share-volume",
    "share-full",
    "share-pip",
    "share-sharing-viewers",
    // No 1.0.0 pictures: what a share is sent at and how it arrives, and
    // the voice bar's "Unstable connection" (after desktop 1.7.0).
    "voice-share-reduced",
    "voice-watching-lossy",
    "voice-unstable",
    "channel-password",
    "channel-password-form",
    // No 1.0.0 pictures: the AFK channel (channel.afk), its menu and form.
    "voice-afk",
    "voice-afk-menu",
    "voice-afk-menu-on",
    "voice-afk-form",
    // No 1.0.0 pictures: the + menu, polls, voice messages and the picture
    // viewer (desktop 1.5).
    "voice-plus-menu",
    "voice-poll-create",
    "voice-poll-open",
    "voice-poll-results",
    "voice-poll-voters",
    "voice-note-message",
    "viewer-paging",
    // No 1.0.0 pictures: text formatting and the unread line (after desktop 1.6.1).
    "voice-chat-formatting",
    // A code block pointed at: its copy button, and the toolbar above it.
    "voice-code-copy",
    // Several connections: Study Hall on screen while in voice on Friday
    // Night Squad, which the voice bar names.
    "voice-two-servers",
    // After desktop 1.7.0: the "Jump to present" pill over a list scrolled back.
    "voice-jump",
    // After desktop 1.7.0: a picture on its way, and one that couldn't be sent.
    "voice-image-sending",
    "voice-image-failed",
    // After desktop 1.7.0: link previews under messages, and the one made
    // while a link is typed.
    "voice-link-preview",
    "voice-link-preview-composer",
    // Webhooks (desktop 1.19): one's message, an embed as GitHub's say it,
    // one with many fields and pictures, two names from one webhook, the
    // question before a masked link opens, and what they look like in pins.
    "voice-webhook",
    "voice-webhook-embed",
    "voice-webhook-fields",
    "voice-webhook-names",
    "voice-webhook-link",
    "voice-webhook-pins",
    // Pictures as the server delivers them, whose size nobody knows before
    // they are here, one that wasn't delivered, and one in the viewer.
    "voice-webhook-pictures",
    "voice-webhook-viewer",
    "voice-webhook-key",
    // The webhook gone, and its key not replaced yet: what the header says.
    "voice-webhook-still",
    // Bots (desktop 1.20): what they post and are asked for beside the
    // member list, a bot's card and menu, and the notice that some need new
    // tokens; the commands after a `/`, all and narrowed; and one being
    // filled in, wrongly, and with someone to find.
    "voice-bots",
    "voice-bot-card",
    "voice-bot-menu",
    "voice-bots-need-token",
    "voice-slash",
    "voice-slash-filter",
    "voice-slash-form",
    "voice-slash-form-wrong",
    "voice-slash-form-find",
    "voice-slash-form-offline",
    "voice-command-again",
    // After desktop 1.10: Play on links in the chat, on a card and in the
    // slim row; and the player in its message, for each service, for one
    // that can't play, half scrolled out, and out of sight with its bar.
    "voice-play-links",
    "voice-play-video",
    "voice-play-live",
    "voice-play-spotify",
    "voice-play-soundcloud",
    "voice-play-error",
    "voice-play-half",
    "voice-play-away",
    // Streams and Watch together: the cards over the message box (C1, C4,
    // C3 in docs/local/streams-watch-together/screens).
    "share-card",
    "share-card-two",
    "share-and-watch-cards",
    // The pane's ⋯ menu, Stop for everyone's question and the line when
    // control is handed to you (E3, E4, E5).
    "voice-watch-menu",
    "voice-watch-stop",
    "voice-watch-handed",
    // Watch together and ben's share both open: one large, the other a
    // small tile beside it (F1, F2).
    "both-watch-large",
    "both-share-large",
    // Watch together in the smallest window, 940x600, with the chat and
    // with it hidden (F3, F4). Larger windows show no difference.
    "voice-watch-small",
    "voice-watch-small-no-chat",
    // When it can't play (G2): with ana in control and with ben, and with
    // Windows' WebView2 missing; then ben's share, waited for and failed.
    "voice-watch-blocked",
    "voice-watch-blocked-viewer",
    "voice-watch-empty",
    "voice-watch-empty-viewer",
    "voice-watch-webview2",
    // After desktop 1.10: a live Twitch channel in it, one that wasn't
    // live, and a tile too small for Twitch's player.
    "voice-watch-live",
    "voice-watch-offline",
    "both-share-twitch",
    "share-waiting",
    "share-failed",
    // The same in a share's own window's box, and in small tiles.
    "share-pip-failed",
    "both-watch-blocked",
    "both-share-failed",
    // Desktop 1.10: nicknames and custom statuses.
    "nickname-members",
    "nickname-member-menu",
    "nickname-client-info",
    "nickname-card",
    "nickname-dialog",
    "nickname-dialog-long",
    "status-menu",
    "status-editor",
    "status-editor-new",
    "status-emoji",
    // Desktop 1.10: joining with an invite link, and making and managing
    // them.
    "invite-offered",
    "invite-offered-local",
    "invite-offered-saved",
    "vstate-invite-over",
    "invite-checking",
    "invite-join",
    "invite-join-first",
    // No 1.0.0 pictures: recording and priority speakers (desktop 1.10).
    "record-menu",
    "record-own",
    "record-other",
    "record-refused",
    "record-saved",
    "priority-speaker",
    // No 1.0.0 pictures: whispers (desktop 1.10); the lists and their editor
    // are in Settings (`whisper-lists`, `whisper-editor`).
    "whisper-own",
    "whisper-other",
    "whisper-both",
    "whisper-refused",
    "invite-over",
    "invite-changed",
    "invite-unreachable",
    "invite-new",
    "invite-made",
    "invite-made-local",
    "invite-made-direct",
    "invite-finding",
    "invite-gone",
    "invite-site-down",
    "invite-list",
    "invite-revoke",
    "invite-channel-menu",
];

/// The server the invite scenes' links lead to.
const RAID: &str = "raid.example.com";

/// A link to a server on the standard port.
pub fn invite_link(host: &str) -> invid_core::invite::Link {
    let token = "Vq3xJ0aWm-7tYbLr_2KdNg";
    invid_core::invite::Link::new(host, 9987, [0x5c; 32], token).expect("a valid link")
}

/// Members with nicknames, on a server that has invites, with ana an admin;
/// `list` is the invites made.
fn invites_view(list: Vec<invid_core::invite::Invite>) -> View {
    let mut view = nicknamed_view();
    as_me(&mut view, ANA);
    view.community.server.name = "Friday Night Squad".into();
    view.community.server.features.push("invite".into());
    let link = invite_link("voice.example.com");
    view.community.reached = Some(invid_core::invite::Reached {
        host: link.host.clone(),
        port: link.port,
        fingerprint: link.fingerprint,
    });
    view.community.invites = Some(list);
    view
}

/// The server of a `server-settings` state: what it can do, and what this
/// person may.
pub(super) fn settings_view(state: &str, view: &mut View) {
    use invid_core::community::{Ban, RENAMES};
    let link = invite_link("voice.example.com");
    view.community.reached = Some(invid_core::invite::Reached {
        host: link.host.clone(),
        port: link.port,
        fingerprint: link.fingerprint,
    });
    let mut invites = invites_made();
    invites[0].channel = Some("Lobby".into());
    view.community.invites = Some(invites);
    let role = |id: &str, name: &str, colour: Option<&str>, position| Role {
        id: id.into(),
        name: name.into(),
        colour: colour.map(Into::into),
        position,
        permissions: Vec::new(),
        mentionable: false,
        hoist: position > 1,
    };
    view.community.roles = vec![
        role("everyone", "everyone", None, 0),
        role("regular", "Regular", None, 1),
        role("caster", "Caster", Some("#3e63dd"), 2),
        role("moderator", "Moderator", Some("#46a758"), 3),
        admin_role(),
    ];
    let ban = |member_id, name: &str, reason: &str| Ban {
        member_id,
        username: name.into(),
        reason: reason.into(),
        banned_by: "ana".into(),
        created_at: 0,
    };
    view.community.bans = Some(vec![
        ban(
            71,
            "quietly-advertising-things",
            "Posted the same link in every channel, then again from two other accounts the same evening",
        ),
        ban(72, "gus", ""),
    ]);
    if state != "server-settings-old" {
        view.community.server.features.push(RENAMES.into());
        view.community.server.name_colour = Some("#46a758".into());
    }
    make_admin(view, BEN);
    if state.starts_with("server-settings-webhooks") {
        webhooks_made(state, view);
    }
    if state.starts_with("server-settings-bots") || state == "server-settings-webhooks-bots" {
        bots_made(state, view);
    }
    let standing = &mut view.board.standing;
    match state {
        "server-settings-moderator" => {
            standing.admin = false;
            standing.roles = vec!["moderator".into()];
            standing.permissions = vec!["role.manage".into(), "member.ban".into()];
        }
        // An Admin has no use for a key.
        "server-settings-key" => standing.admin = false,
        _ => {}
    }
}

/// What Integrations shows: webhooks in a text channel, one that waits for
/// its key and one in a voice channel's chat, on a server that takes posts.
fn webhooks_made(state: &str, view: &mut View) {
    use invid_core::webhook::{FEATURE, Webhook};
    let text = |id: &str| Row::Text {
        id: id.into(),
        name: id.into(),
        details: Details {
            can_send_text: true,
            ..Default::default()
        },
        can_send: true,
    };
    let mut rows = vec![text("alerts"), text("deploys")];
    for c in view.channels.iter().filter_map(super::model::channel) {
        let mut row = super::fixtures::voice_row(c.id, c.name, c.details.is_default);
        if let Row::Voice { details, .. } = &mut row {
            // The first one's chat is not for this person to write in.
            details.can_send_text = !details.is_default;
        }
        rows.push(row);
    }
    let voice = |default: bool| {
        (rows.iter().filter_map(super::model::channel))
            .find(|c| c.voice && c.details.is_default == default)
            .map_or_else(String::new, |c| c.id.to_owned())
    };
    let now = super::session::now_ms();
    let minute = 60_000;
    let hook = |n: u64, name: &str, channel: String, creator: (u64, &str), used, ready| Webhook {
        id: (1 << 52) + n,
        name: name.into(),
        channel,
        creator: creator.0,
        creator_name: creator.1.into(),
        created_at: now - 9 * 24 * 60 * minute,
        last_used: used,
        ready,
    };
    let list = match state {
        "server-settings-webhooks-empty" => Vec::new(),
        _ => vec![
            hook(
                0,
                "GitHub",
                "deploys".into(),
                (BEN, "ben"),
                Some(now - 4 * minute),
                true,
            ),
            hook(
                1,
                "Grafana",
                "alerts".into(),
                (ANA, "ana"),
                Some(now - 26 * 60 * minute),
                true,
            ),
            hook(
                2,
                "Nightly backup of the match server and its replays, east",
                "alerts".into(),
                (ANA, "ana"),
                None,
                true,
            ),
            hook(
                3,
                "Tournament results",
                voice(false),
                (BEN, "ben"),
                None,
                false,
            ),
            hook(
                4,
                "Server status",
                voice(true),
                (ANA, "ana"),
                Some(now - minute),
                true,
            ),
        ],
    };
    view.channels = Arc::new(rows);
    let c = &mut *view.community;
    c.server.features.push(FEATURE.into());
    c.webhooks = Some(list);
    c.integrations_port = (!state.ends_with("-off")).then_some(9989);
    if state == "server-settings-webhooks-made-local"
        && let Some(reached) = &mut c.reached
    {
        reached.host = "192.168.1.20".into();
    }
    if state == "server-settings-webhooks-made-owner" {
        c.server.address = Some(invid_core::invite::PublicAddress {
            host: "voice.lan".into(),
            port: 9987,
        });
    }
    if state == "server-settings-webhooks-failed" {
        c.webhooks = None;
        c.webhooks_refused = Some("The server is busy. Try again in a moment.".into());
    }
}

/// The bots of the scenes: Dice is connected, Music isn't.
const DICE: u64 = (1 << 52) + 20;
const MUSIC: u64 = (1 << 52) + 21;

/// What Integrations shows of bots: one running, one that needs a new token
/// and one never started, made by two people.
fn bots_made(state: &str, view: &mut View) {
    use invid_core::bot::{Bot, BotDevice, FEATURE, Person};
    let now = super::session::now_ms();
    let hour = 3_600_000;
    let person = |id, name: &str| Person {
        id,
        name: name.into(),
    };
    let device = |id: &str, added: u64, seen: Option<u64>, connected| BotDevice {
        id: id.into(),
        created_at: now - added * hour,
        last_seen: seen.map(|h| now - h * hour),
        connected,
    };
    let bot = |id, name: &str, by, token_by, needs_token, devices| Bot {
        id,
        name: name.into(),
        creator: by,
        created_at: now - 300 * hour,
        token_by,
        needs_token,
        devices,
    };
    let (ana, ben) = (person(ANA, "ana"), person(BEN, "ben"));
    let list = vec![
        bot(
            DICE,
            "Dice",
            ben.clone(),
            ben.clone(),
            false,
            vec![
                device("d1", 72, Some(0), true),
                device("d2", 290, Some(80), false),
            ],
        ),
        bot(
            MUSIC,
            "Music",
            ana.clone(),
            ana.clone(),
            true,
            vec![device("d3", 200, Some(27), false)],
        ),
        bot(
            MUSIC + 1,
            "Scoreboard of the eastern winter tournament and its friends",
            ana,
            ben,
            false,
            Vec::new(),
        ),
    ];
    let mut dice = member(DICE, "Dice", None);
    dice.kind = AuthorKind::Bot;
    let mut members = (*view.members).clone();
    members.push(dice);
    view.members = Arc::new(members);
    let c = &mut *view.community;
    c.server.features.push(FEATURE.into());
    c.bots = Some(match state {
        "server-settings-bots-empty" => Vec::new(),
        _ => list,
    });
    if state == "server-settings-bots-failed" {
        c.bots = None;
        c.bots_refused = Some("The server is busy. Try again in a moment.".into());
    }
}

/// What the bots of the scenes can be asked for.
fn bot_commands() -> Vec<invid_core::command::BotCommands> {
    use invid_core::command::{BotCommands, CommandOption, OptionKind, SlashCommand};
    let option = |name: &str, description: &str, kind, required| CommandOption {
        name: name.into(),
        description: description.into(),
        kind,
        required,
    };
    let command = |name: &str, description: &str, options| SlashCommand {
        name: name.into(),
        description: description.into(),
        options,
    };
    vec![
        BotCommands {
            id: MUSIC,
            name: "Music".into(),
            commands: vec![
                command("play", "Play a song in your channel", Vec::new()),
                command("repeat", "Play the last song again", Vec::new()),
            ],
        },
        BotCommands {
            id: DICE,
            name: "Dice".into(),
            commands: vec![
                command(
                    "roll",
                    "Roll some dice",
                    vec![
                        option("for", "Who the roll is for", OptionKind::User, false),
                        option(
                            "sides",
                            "How many sides each has",
                            OptionKind::Integer,
                            true,
                        ),
                    ],
                ),
                command(
                    "remind",
                    "Say something later",
                    vec![
                        option("text", "What to say", OptionKind::String, true),
                        option("minutes", "How long from now", OptionKind::Integer, true),
                        option("aloud", "Mention everyone too", OptionKind::Boolean, true),
                        option("who", "Whom to remind", OptionKind::User, false),
                        option(
                            "where",
                            "The channel to say it in",
                            OptionKind::Channel,
                            false,
                        ),
                        option("role", "A role to mention", OptionKind::Role, false),
                    ],
                ),
                command("coin", "Heads or tails", Vec::new()),
            ],
        },
    ]
}

/// Lobby's chat with a bot that answers a command, one that is away, and a
/// person's words that only look like a command.
fn bots_view(state: &str) -> View {
    use invid_core::command::{Argument, ArgumentValue, Invocation};
    let mut view = server_view();
    let mut dice = member(DICE, "Dice", None);
    dice.kind = AuthorKind::Bot;
    dice.roles = vec!["games".into()];
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
        dice,
    ]);
    let known = |user_id, name: &str, kind| invid_core::community::KnownMember {
        user_id,
        name: name.into(),
        nickname: None,
        role_ids: Vec::new(),
        last_seen: Some(super::session::now_ms() - 7_200_000),
        timeout_until: None,
        kind,
    };
    view.community.known = Some(vec![
        known(ANA, "ana", AuthorKind::Person),
        known(BEN, "ben", AuthorKind::Person),
        known(EVE, "eve", AuthorKind::Person),
        known(DICE, "Dice", AuthorKind::Bot),
        known(MUSIC, "Music", AuthorKind::Bot),
    ]);
    view.community.roles.push(invid_core::community::Role {
        id: "games".into(),
        name: "Games".into(),
        colour: Some("#46a758".into()),
        position: 3,
        permissions: Vec::new(),
        mentionable: true,
        hoist: false,
    });
    let features = &mut view.community.server.features;
    features.push(invid_core::bot::FEATURE.into());
    features.push(invid_core::command::FEATURE.into());
    view.community.commands = Arc::new(bot_commands());
    view.text.can_command = true;
    let mut asked = message(91, (ANA, "ana"), "/roll sides:20 for:@ben", 9, false);
    asked.command = Some(Invocation {
        bot: DICE,
        name: "roll".into(),
        args: vec![
            Argument {
                name: "for".into(),
                value: ArgumentValue::User(BEN),
            },
            Argument {
                name: "sides".into(),
                value: ArgumentValue::Integer(20),
            },
        ],
    });
    let mut answer = message(
        92,
        (DICE, "Dice"),
        "ben rolled **17**. [How it works](https://dice.example.com/fair)",
        9,
        false,
    );
    answer.kind = AuthorKind::Bot;
    answer.reply_to = Some(91);
    let mut again = message(93, (DICE, "Dice"), "That beats ana's 12.", 8, false);
    again.kind = AuthorKind::Bot;
    let mut sly = message(96, (ANA, "ana"), "/remind text:tea", 4, false);
    sly.command = Some(Invocation {
        bot: DICE,
        name: "remind".into(),
        args: vec![
            Argument {
                name: "text".into(),
                value: ArgumentValue::String("spam who: @eve".into()),
            },
            Argument {
                name: "minutes".into(),
                value: ArgumentValue::Integer(30),
            },
        ],
    });
    let mut coin = message(97, (BEN, "ben"), "/coin", 3, false);
    coin.command = Some(Invocation {
        bot: DICE,
        name: "coin".into(),
        args: Vec::new(),
    });
    let mut thanks = message(94, (BEN, "ben"), "thanks!", 7, false);
    thanks.reply_to = Some(92);
    // A command edited in an older app: words again, and no command.
    let typed = message(95, (ANA, "ana"), "/roll sides:6", 5, true);
    view.text.messages = Arc::new(vec![asked, answer, again, thanks, typed, sly, coin]);
    as_me(&mut view, BEN);
    if state == "voice-bots-need-token" {
        make_admin(&mut view, BEN);
        view.community.bots_need_token = Some(invid_core::bot::NeedToken {
            seq: 1,
            bots: vec![
                invid_core::bot::Person {
                    id: DICE,
                    name: "Dice".into(),
                },
                invid_core::bot::Person {
                    id: MUSIC,
                    name: "Music".into(),
                },
            ],
        });
    }
    if state == "voice-bot-card" || state == "voice-bot-menu" {
        make_admin(&mut view, BEN);
        let mut made = server_view();
        bots_made("", &mut made);
        view.community.bots = made.community.bots.clone();
    }
    view
}

/// Live, used-up, paused, expired and revoked invites, as the server orders them.
fn invites_made() -> Vec<invid_core::invite::Invite> {
    use invid_core::invite::Invite;
    let now = super::session::now_ms();
    let hour = 3_600_000;
    let invite = |n: u8, creator, name: &str| Invite {
        token: format!("Vq3xJ0aWm-7tYbLr_2KdN{}", char::from(b'a' + n)),
        creator,
        creator_name: name.into(),
        channel: None,
        created_at: now - hour,
        expires_at: None,
        max_uses: None,
        uses: 0,
        revoked: false,
        paused: None,
    };
    vec![
        Invite {
            channel: Some("lobby".into()),
            expires_at: Some(now + 7 * 24 * hour - 60_000),
            max_uses: Some(10),
            uses: 3,
            ..invite(0, ANA, "ana")
        },
        invite(1, EVE, "eve"),
        Invite {
            channel: Some("gone".into()),
            expires_at: Some(now + 40 * 60_000),
            uses: 1,
            ..invite(2, 77, "someone-with-a-rather-long-account-name")
        },
        Invite {
            max_uses: Some(1),
            uses: 1,
            ..invite(3, ANA, "ana")
        },
        invite(7, invid_core::invite::PANEL, "The web panel"),
        Invite {
            uses: 2,
            paused: Some(invid_core::invite::Pause::Permission),
            ..invite(6, EVE, "eve")
        },
        Invite {
            expires_at: Some(now - hour),
            uses: 12,
            ..invite(4, EVE, "eve")
        },
        Invite {
            revoked: true,
            max_uses: Some(5),
            ..invite(5, ANA, "ana")
        },
    ]
}

/// The join dialog's state for a scene.
fn invite_step(state: &str) -> Option<super::session::links::Step> {
    use super::session::links::{Refused, Step};
    let link = invite_link(RAID);
    let preview = invid_core::invite::Preview::made_up(link, "Thursday Raiders", 14);
    Some(match state {
        "invite-offered" | "invite-offered-local" | "invite-offered-saved" => Step::Offered,
        "invite-checking" => Step::Checking,
        "invite-join" | "invite-join-first" => Step::Ready(preview),
        "invite-over" => Step::Refused(
            Some(preview),
            Refused::Over("This invite is no longer valid.".into()),
        ),
        "invite-changed" => Step::Refused(None, Refused::Certificate { trusted: true }),
        "invite-unreachable" => {
            Step::Refused(None, Refused::Other("Unable to reach this server.".into()))
        }
        _ => return None,
    })
}

/// The messages with a wide and a small link preview picture in
/// voice-link-preview.
const LINK_WIDE: u64 = 71;
const LINK_SMALL: u64 = 72;

/// Lobby's chat with three link previews: a wide picture, a small square
/// one and none, on a server with `link.preview`.
fn link_preview_view(state: &str) -> View {
    use invid_core::text::LinkPreview;
    let mut view = server_view();
    view.community.server.features.push("link.preview".into());
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
        member(CARA, "cara", Some("lobby")),
    ]);
    if state == "voice-link-preview-composer" {
        view.text.messages = Arc::new(vec![message(
            70,
            (ANA, "ana"),
            "did the update land yet?",
            6,
            false,
        )]);
        as_me(&mut view, BEN);
        return view;
    }
    let mut wide = message(
        LINK_WIDE,
        (ANA, "ana"),
        "patch notes are up https://store.example.com/news/patch-12",
        9,
        false,
    );
    wide.preview = Some(LinkPreview {
        url: "https://store.example.com/news/patch-12".into(),
        title: "Patch 12: new maps, ranked changes and a fix for the long-standing audio bug"
            .into(),
        description: Some(
            "Two new maps join the pool, ranked placements are shorter, and voice chat no longer cuts out after a round restart.".into(),
        ),
        site: Some("Example Games".into()),
        image: Some((480, 252)),
    });
    let mut small = message(
        LINK_SMALL,
        (CARA, "cara"),
        "this overlay is handy https://github.com/example/overlay",
        6,
        false,
    );
    small.preview = Some(LinkPreview {
        url: "https://github.com/example/overlay".into(),
        title: "example/overlay: a tiny in-game overlay for timers and notes".into(),
        description: Some(
            "Contribute to example/overlay development by creating an account on GitHub.".into(),
        ),
        site: Some("GitHub".into()),
        image: Some((160, 160)),
    });
    let mut text_only = message(
        73,
        (BEN, "ben"),
        "and the setup guide: https://docs.example.org/guide/setup",
        2,
        false,
    );
    text_only.preview = Some(LinkPreview {
        url: "https://docs.example.org/guide/setup".into(),
        title: "Setting up · Example docs".into(),
        description: Some("Install, sign in and connect your first server in five minutes.".into()),
        site: Some("docs.example.org".into()),
        image: None,
    });
    view.text.messages = Arc::new(vec![wide, small, text_only]);
    as_me(&mut view, BEN);
    view
}

/// The webhook in the voice-webhook scenes, numbered as the server numbers
/// them, and its message with embeds.
const HOOK: (u64, &str) = (1 << 52, "Builds");
pub(super) const HOOKED: u64 = 81;

/// A post with a picture in every place that takes one, and a second card
/// whose picture wasn't delivered.
fn pictured() -> (serde_json::Value, serde_json::Value) {
    use serde_json::json;
    let webhook = json!({"name": "Grafana", "avatar": "p0"});
    let embeds = json!([{
        "color": 0xf2_a900,
        "author": {"name": "Alerting", "icon_url": "https://grafana.example.com/bell.png", "icon_picture": "p2"},
        "title": "Voice relay, last hour",
        "url": "https://grafana.example.com/d/relay",
        "description": "Loss is back under **0.1%**.",
        "thumbnail": {"url": "https://grafana.example.com/logo.png", "picture": "p3"},
        "image": {"url": "https://grafana.example.com/render/8.png", "picture": "p1"},
        "footer": {"text": "Grafana 11", "icon_url": "https://grafana.example.com/g.png", "icon_picture": "p4"},
    }, {
        "title": "Memory, last hour",
        "image": {"url": "https://grafana.example.com/render/9.png", "picture": "p5"},
    }]);
    (webhook, embeds)
}

/// Its pictures as the server lists them; the last wasn't delivered.
fn picture_slots() -> Vec<invid_core::text::PictureSlot> {
    (0..6)
        .map(|n| invid_core::text::PictureSlot {
            name: format!("p{n}"),
            id: (n < 5).then(|| format!("att_{n}")),
            mime: "image/png".into(),
            size: None,
        })
        .collect()
}

/// A PNG file's bytes, read as those the server delivers are.
fn delivered(
    width: u32,
    height: u32,
    colour: impl Fn(u32, u32) -> [u8; 4],
) -> Option<Arc<gpui::RenderImage>> {
    let picture = image::RgbaImage::from_fn(width, height, |x, y| image::Rgba(colour(x, y)));
    let mut file = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut file, image::ImageFormat::Png).ok()?;
    super::media::decode(file.get_ref(), "image/png", true)
}

/// Lobby's chat with what webhooks post there.
fn webhook_view(state: &str) -> View {
    use invid_core::text::PictureSlot;
    use serde_json::json;
    let mut view = server_view();
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
    ]);
    let picture = |name: &str, w, h| PictureSlot {
        name: name.into(),
        id: Some("att_picture".into()),
        mime: "image/png".into(),
        size: Some((w, h)),
    };
    let ana = message(80, (ANA, "ana"), "is the build done yet?", 12, false);
    let mut hooked = message(HOOKED, HOOK, "", 9, false);
    let mut after = message(83, (BEN, "ben"), "nice, updating now", 5, false);
    let messages = match state {
        "voice-webhook-embed" => {
            hooked.set_webhook(
                &json!({"name": "GitHub", "avatar": "p0"}),
                &json!([{
                    "color": 0x2ea043,
                    "author": {"name": "ana", "url": "https://github.com/ana", "icon_url": "https://avatars.example.com/ana.png", "icon_picture": "p1"},
                    "title": "[example/overlay:main] 2 new commits",
                    "url": "https://github.com/example/overlay/compare/41c0b2a...9f3d1e7",
                    "description": "[`9f3d1e7`](https://github.com/example/overlay/commit/9f3d1e7) Keep the timer's place after a resize - ana\n[`c84aa02`](https://github.com/example/overlay/commit/c84aa02) Fix **flicker** on Windows 10 - ben",
                }]),
                vec![picture("p0", 64, 64), picture("p1", 64, 64)],
            );
            vec![ana, hooked, after]
        }
        "voice-webhook-fields" => {
            hooked.set_webhook(
                &json!({"name": "Grafana", "avatar": null}),
                &json!([{
                    "color": 0xf2_a900,
                    "title": "High memory on voice-2",
                    "url": "https://grafana.example.com/alerting/7",
                    "description": "Memory has been over **90%** for 5 minutes.",
                    "fields": [
                        {"name": "Host", "value": "voice-2", "inline": true},
                        {"name": "Used", "value": "`14.6 GB`", "inline": true},
                        {"name": "Limit", "value": "16 GB", "inline": true},
                        {"name": "Since", "value": "07:41", "inline": true},
                        {"name": "Region", "value": "Sydney", "inline": true},
                        {"name": "What to do", "value": "> Restart the relay, or read [the guide](https://docs.example.com/memory)."},
                    ],
                    "thumbnail": {"url": "https://grafana.example.com/logo.png", "picture": "p0"},
                    "image": {"url": "https://grafana.example.com/render/7.png", "picture": "p1"},
                    "footer": {"text": "Grafana 11"},
                    "timestamp": "2026-12-14T07:46:00Z",
                }, {
                    // Its picture couldn't be fetched.
                    "title": "Disk space is back to normal",
                    "description": "voice-1 has 212 GB free.",
                    "image": {"url": "https://grafana.example.com/render/6.png", "picture": "p2"},
                }]),
                vec![
                    picture("p0", 160, 160),
                    picture("p1", 800, 300),
                    PictureSlot { name: "p2".into(), ..Default::default() },
                ],
            );
            vec![hooked]
        }
        "voice-webhook-pictures" | "voice-webhook-viewer" => {
            let (webhook, embeds) = pictured();
            hooked.set_webhook(&webhook, &embeds, picture_slots());
            vec![ana, hooked]
        }
        "voice-webhook-names" => {
            let post = |id, name: &str, body: &str, minutes| {
                let mut m = message(id, HOOK, body, minutes, false);
                m.set_webhook(&json!({"name": name}), &json!([]), Vec::new());
                m
            };
            let answer = |id, (author_id, author): (u64, &str), kind, minutes| {
                let mut m = message(id, (BEN, "ben"), "noted", minutes, false);
                m.reply_to = Some(id - 50);
                m.quote = Some(invid_core::text::Quote {
                    author_id,
                    kind,
                    author: author.into(),
                    words: "all checks pass".into(),
                });
                m
            };
            let long = "ana \u{b7} yes, go ahead and send it to everyone who asked";
            vec![
                ana,
                post(81, "Deploys", "Staging is on `9f3d1e7`", 9),
                post(82, "Deploys", "Production is on `9f3d1e7`", 8),
                post(84, "Uptime", "All 6 checks pass", 7),
                // Named as a person here is: the tag tells them apart.
                post(85, "ana", "free gems, honest", 6),
                message(86, (ANA, "ana"), "that one isn't me", 5, false),
                // Replies to messages that aren't loaded.
                answer(87, (HOOK.0, long), AuthorKind::Webhook, 4),
                answer(88, (ANA, "ana"), AuthorKind::Person, 3),
            ]
        }
        _ => {
            hooked.content = Content::Text {
                body:
                    "**Build 412** passed: [see the log](https://ci.example.com/runs/412?from=chat)"
                        .into(),
                verified: true,
                attachments: 0,
            };
            hooked.set_webhook(&json!({}), &json!([]), Vec::new());
            after.reply_to = Some(HOOKED);
            // As typed, in a person's message.
            let typed = message(
                84,
                (ANA, "ana"),
                "[see the log](https://ci.example.com/runs/412)",
                4,
                false,
            );
            vec![ana, hooked, after, typed]
        }
    };
    if state == "voice-webhook-pins" {
        let mut card = message(82, HOOK, "", 8, false);
        card.set_webhook(
            &json!({"name": "GitHub"}),
            &json!([{"title": "Release 2.4 published"}]),
            Vec::new(),
        );
        view.text.pins = Some(Arc::new(vec![messages[1].clone(), card]));
    }
    view.text.messages = Arc::new(messages);
    let still = state == "voice-webhook-still";
    (view.text.webhook_reads, view.text.webhook_still_reads) = (!still, still);
    view.text.webhook_key_changed = state == "voice-webhook-key";
    as_me(&mut view, BEN);
    view
}

/// The message whose card has Play in the voice-play scenes.
const PLAY_CARD: u64 = 74;

/// Lobby's chat with a link that plays in a card, and two in slim rows:
/// Watch together takes a live channel too, but no clip. The card is the
/// scene's service's; where the chat is scrolled there is more to scroll.
fn play_links_view(state: &str) -> View {
    use invid_core::text::LinkPreview;
    let mut view = link_preview_view("");
    as_me(&mut view, ANA);
    let features = &mut view.community.server.features;
    features.extend(["watch".into(), invid_core::watch::TWITCH.into()]);
    view.voice.channel = Some("lobby".into());
    view.voice.watch.can_start = true;
    let (url, title, by, site) = match state {
        "voice-play-spotify" => (
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
            "Slow Morning",
            "The Early Trains",
            "Spotify",
        ),
        "voice-play-soundcloud" => (
            "https://soundcloud.com/early-trains/night-bus",
            "Night Bus",
            "The Early Trains",
            "SoundCloud",
        ),
        "voice-play-live" => (
            "https://www.twitch.tv/some_body",
            "some_body - Twitch",
            "Ranked all evening",
            "Twitch",
        ),
        _ => (
            "https://www.youtube.com/watch?v=M7lc1UVf-VE",
            "Ranked scrim highlights — week 12",
            "Modes Server",
            "YouTube",
        ),
    };
    let body = format!("have a look {url}");
    let mut card = message(PLAY_CARD, (BEN, "ben"), &body, 9, false);
    card.preview = Some(LinkPreview {
        url: url.into(),
        title: title.into(),
        description: Some(by.into()),
        site: Some(site.into()),
        image: Some((480, 270)),
    });
    let live = message(
        75,
        (CARA, "cara"),
        "she's live now: https://www.twitch.tv/some_body",
        5,
        false,
    );
    let clip = message(
        76,
        (BEN, "ben"),
        "this one https://clips.twitch.tv/BoldCleverOtter",
        2,
        false,
    );
    view.text.messages = Arc::new(match state {
        "voice-play-links" => vec![card, live, clip],
        "voice-play-half" | "voice-play-away" => {
            let line = |id: u64| {
                let who = [(ANA, "ana"), (CARA, "cara")][(id % 2) as usize];
                let what = ["the second round though", "that last hold was unreal"];
                message(id, who, what[(id / 2 % 2) as usize], 8, false)
            };
            let before = (44..PLAY_CARD).map(line);
            let after = (PLAY_CARD + 1..120).map(line);
            before.chain([card]).chain(after).collect()
        }
        _ => vec![card, clip],
    });
    view
}

/// The id of the message whose second spoiler is open in
/// voice-chat-formatting.
pub(super) const SPOILERS: u64 = 65;

/// Ben in Lobby, read up to his own message: below it, a message for each
/// kind of formatting, and the unread line above the first.
fn formatting_view() -> View {
    let mut view = server_view();
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
        member(CARA, "cara", Some("lobby")),
    ]);
    let cara = (CARA, "cara");
    let ana = (ANA, "ana");
    view.text.messages = Arc::new(vec![
        message(60, ana, "anyone up for scrims tonight?", 14, false),
        message(61, (BEN, "ben"), "**yes**, after 8", 13, false),
        message(
            62,
            cara,
            "Formatting check: **bold**, *italic*, __underline__, ~~struck~~ and `inline code`",
            9,
            false,
        ),
        message(
            63,
            ana,
            "> **ben**: after 8\n> works?\nworks for me <@2>, rules at https://example.com/rules_v2",
            8,
            false,
        ),
        message(
            64,
            cara,
            "```rust\nfn main() { println!(\"gg\"); } // well played\n```\n```diff\n-old_map\n+new_map\n```",
            7,
            false,
        ),
        message(
            SPOILERS,
            ana,
            "the ending: ||the butler did it|| and ||**this one** is open|| :fire:",
            6,
            false,
        ),
        message(
            66,
            cara,
            "nested **bold *and italic*** and ||__an underlined spoiler__||, \\*kept as typed\\*, snake_case_name",
            5,
            true,
        ),
        // Under the same author line, so its code starts at the row's top.
        message(
            67,
            cara,
            "```json\n{ \"name\": \"Lobby\", \"slots\": 12, \"locked\": false }\n```",
            4,
            false,
        ),
    ]);
    view.text.last_read = 61;
    view.text.badges = Arc::new(std::collections::HashMap::from([(
        "lobby".to_owned(),
        invid_core::text::Badge {
            unread: 6,
            ..Default::default()
        },
    )]));
    as_me(&mut view, BEN);
    view
}

/// Code in more languages, all of it read. The pointer is left over the
/// grouped one-line block (`fixtures::pointer`).
fn code_view() -> View {
    let mut view = formatting_view();
    let cara = (CARA, "cara");
    let ana = (ANA, "ana");
    let block = |lang: &str, code: &str| format!("```{lang}\n{code}\n```");
    view.text.messages = Arc::new(vec![
        message(
            70,
            ana,
            &block(
                "python",
                "@cache\ndef pick(self, maps: list, count=3):\n    \"\"\"The next maps.\"\"\"\n    return random.sample(maps, count)  # no repeats",
            ),
            9,
            false,
        ),
        message(
            71,
            ana,
            &block(
                "bash",
                "sudo systemctl restart \"$SERVICE\" # then try again",
            ),
            9,
            false,
        ),
        message(
            72,
            cara,
            &block(
                "yaml",
                "# the bot\nserver:\n  port: 9987\n  name: \"Modes\"\n  public: true",
            ),
            7,
            false,
        ),
        message(
            73,
            cara,
            &block(
                "html",
                "<a class=\"map\" href=\"/harbour\">Harbour &amp; docks</a> <!-- soon -->",
            ),
            7,
            false,
        ),
        message(
            74,
            ana,
            &block("css", ".map:hover {\n  color: #ff5c78;\n  padding: 4px;\n}"),
            5,
            false,
        ),
        message(
            75,
            ana,
            &block("", "no language: let it = \"plain\";"),
            5,
            false,
        ),
    ]);
    view.text.last_read = 75;
    view.text.badges = Default::default();
    view
}

/// Ben in Lobby with a long, fully read conversation (voice-jump); the
/// preview scrolls it back, see `Chat::scroll_to_for_test`.
fn jump_view() -> View {
    let mut view = server_view();
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
        member(CARA, "cara", Some("lobby")),
    ]);
    let bodies = [
        "anyone up for scrims tonight?",
        "yes, after 8 works for me",
        "a longer message that wraps across the line because it keeps going with more words than fit in one row at this width",
        "gg",
    ];
    let people = [(ANA, "ana"), (BEN, "ben"), (CARA, "cara")];
    let messages: Vec<_> = (0..60u64)
        .map(|i| {
            message(
                100 + i,
                people[(i % 3) as usize],
                bodies[(i % 4) as usize],
                200 - i,
                false,
            )
        })
        .collect();
    view.text.last_read = 159;
    view.text.messages = Arc::new(messages);
    as_me(&mut view, BEN);
    view
}

/// Ben, Ana and Cara in a server that has polls; Ben is "me".
fn poll_view(state: &str) -> View {
    use invid_core::text::{Attachment, Poll, PollAnswer, VoiceInfo};
    let mut view = server_view();
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
        member(CARA, "cara", Some("lobby")),
    ]);
    view.community.server.features.push("poll.create".into());
    view.text.can_poll = true;
    let now = super::session::now_ms();
    let voted = matches!(state, "voice-poll-results" | "voice-poll-voters");
    let mut poll = message(50, (ANA, "ana"), "", 4, false);
    poll.poll = Some(Poll {
        question: "Which map tonight?".into(),
        multi: false,
        ends_at: now + 23 * 3_600_000 + 60_000,
        ended: false,
        answers: vec![
            PollAnswer {
                text: "Harbour".into(),
                voters: if voted { vec![ANA, BEN] } else { vec![ANA] },
            },
            PollAnswer {
                text: "Foundry".into(),
                voters: vec![CARA],
            },
            PollAnswer {
                text: "Skyline".into(),
                voters: Vec::new(),
            },
        ],
    });
    poll.content = Content::Unencrypted("Which map tonight?".into());
    let mut messages = vec![message(49, (CARA, "cara"), "poll time", 5, false), poll];
    if voted {
        let mut closed = message(51, (CARA, "cara"), "", 2, false);
        closed.poll = Some(Poll {
            question: "Pizza or tacos?".into(),
            multi: true,
            ends_at: now - 60_000,
            ended: true,
            answers: vec![
                PollAnswer {
                    text: "Pizza".into(),
                    voters: vec![ANA, CARA, BEN],
                },
                PollAnswer {
                    text: "Tacos".into(),
                    voters: vec![CARA],
                },
            ],
        });
        closed.content = Content::Unencrypted("Pizza or tacos?".into());
        messages.push(closed);
    }
    if state == "voice-note-message" {
        let mut note = message(52, (ANA, "ana"), "", 1, false);
        note.attachments = vec![Attachment {
            kind: invid_core::text::MediaKind::Audio,
            mime: "audio/ogg".into(),
            size: 18_000,
            name: "voice-message.ogg".into(),
            voice: Some(VoiceInfo {
                duration_ms: 14_000,
                waveform: (0..50).map(|i| ((i * 37) % 90 + 10) as u8).collect(),
            }),
        }];
        if let Content::Text { attachments, .. } = &mut note.content {
            *attachments = 1;
        }
        messages = vec![messages.remove(0), note];
    }
    if state == "viewer-paging" {
        let mut pictures = message(53, (ANA, "ana"), "two from the match", 1, false);
        pictures.attachments = (0..2)
            .map(|i| Attachment {
                kind: invid_core::text::MediaKind::Image,
                mime: "image/png".into(),
                size: 68,
                name: format!("shot-{}.png", i + 1),
                voice: None,
            })
            .collect();
        if let Content::Text { attachments, .. } = &mut pictures.content {
            *attachments = 2;
        }
        messages = vec![pictures];
    }
    view.text.messages = Arc::new(messages);
    as_me(&mut view, BEN);
    view
}

/// Ben shares and ana watches; with `share.viewers` and `channel.password`.
fn share_view() -> View {
    let mut view = server_view();
    let lobby = Some("lobby");
    view.members = Arc::new(vec![
        member(ANA, "ana", lobby),
        member(BEN, "ben", lobby),
        member(CARA, "cara", lobby),
    ]);
    let mut den = voice_row("den", "Den", false);
    if let Row::Voice { details, .. } = &mut den {
        details.has_password = true;
    }
    view.channels = Arc::new(vec![
        voice_row("lobby", "Lobby", true),
        voice_row("gaming", "Gaming", false),
        den,
    ]);
    let features = &mut view.community.server.features;
    // What an Invid 1.4 server lists.
    features.extend(
        [
            "categories",
            "channel.description",
            "channel.limit",
            "members.list",
            "member.leave",
            "category.image",
            "share.viewers",
            "channel.password",
        ]
        .map(Into::into),
    );
    view.voice.share.sharers = vec![BEN];
    view.voice.share.watching = Some(BEN);
    view.voice.share.viewers.insert(BEN, vec![ANA, CARA]);
    // How ben's share arrives here (D1).
    view.voice.share.arriving.insert(
        BEN,
        invid_core::share::Arriving {
            fps: 30,
            loss_tenths: 0,
            delay_ms: 80,
            keyframes_expired: 0,
        },
    );
    view.voice.speaking = Vec::new();
    view
}

/// Ana in Lobby, watching nothing, with cards for what is live: ben's
/// Watch together (C2), ben's share (C1), ben's and cara's (C4), or
/// cara's share and then ben's Watch together (C3).
fn cards_view(state: &str) -> View {
    let mut view = share_view();
    as_me(&mut view, ANA);
    let share = &mut view.voice.share;
    share.watching = None;
    share.viewers.clear();
    share.sharers = match state {
        "share-card" => vec![BEN],
        "share-card-two" => vec![BEN, CARA],
        "share-and-watch-cards" => vec![CARA],
        _ => Vec::new(),
    };
    // A viewer the channel list doesn't show, so the counts match.
    const DANA: u64 = 4;
    if share.sharers.contains(&BEN) {
        share.viewers.insert(BEN, vec![CARA, DANA]);
    }
    if share.sharers.contains(&CARA) {
        share.viewers.insert(CARA, vec![BEN]);
    }
    if matches!(state, "voice-watch-join" | "share-and-watch-cards") {
        use invid_core::watch::{Item, Notice, Session};
        let title = "Ranked scrim highlights — week 12";
        view.community.server.features.push("watch".into());
        view.voice.watch = Box::new(invid_core::watch::View {
            channel: Some("lobby".into()),
            session: Some(Session {
                controller_id: BEN,
                viewers: vec![BEN, CARA],
                current: Some(Item {
                    id: "w1".into(),
                    provider: "youtube".into(),
                    media_id: "M7lc1UVf-VE".into(),
                    url: "https://www.youtube.com/watch?v=M7lc1UVf-VE".into(),
                    title: title.into(),
                    added_by: BEN,
                }),
                playing: true,
                ..Default::default()
            }),
            can_start: true,
            notices: vec![Notice {
                serial: 1,
                channel: "lobby".into(),
                started: true,
                user: BEN,
                title: title.into(),
                item: "w1".into(),
            }],
            ..Default::default()
        });
    }
    view
}

/// Ana and ben watching together in Lobby (E1 to E6), nothing shared, or
/// with ben's share open too (F1, F2).
fn watch_scene_view(state: &str) -> View {
    let mut view = share_view();
    as_me(&mut view, ANA);
    if !state.starts_with("both-") {
        view.voice.share = Default::default();
    }
    view.community.server.features.push("watch".into());
    if state == "voice-watch-stop" {
        // A server that can end it for everyone (E4).
        view.community
            .server
            .features
            .push(invid_core::watch::STOP.into());
    }
    let mut watch = super::fixtures::watch_view(state);
    if state == "voice-watch-handed" {
        // Ben had been in control and handed it to ana.
        watch.control.push(invid_core::watch::ControlMessage {
            serial: 1,
            channel: "lobby".into(),
            control: invid_core::watch::Control::Handed { by: BEN },
        });
        watch.controls = 1;
    }
    if state == "voice-watch-queue" {
        // Ana added one, told in the chat with Show queue (E2).
        watch.notices.push(invid_core::watch::Notice {
            serial: 1,
            channel: "lobby".into(),
            started: false,
            user: ANA,
            title: "Flickermood by Forss".into(),
            item: "w3".into(),
        });
    }
    let twitch = [
        "voice-watch-live",
        "voice-watch-offline",
        "both-share-twitch",
    ];
    if twitch.contains(&state) {
        let features = &mut view.community.server.features;
        features.push(invid_core::watch::TWITCH.into());
        let session = watch.session.as_mut().unwrap();
        (session.playing, session.position_ms) = (true, 0);
        let item = session.current.as_mut().unwrap();
        item.provider = "twitch".into();
        item.media_id = "channel/some_body".into();
        item.url = "https://www.twitch.tv/some_body".into();
        item.title = "twitch.tv/some_body".into();
    }
    view.voice.watch = Box::new(watch);
    view
}

/// An AFK channel, Away, 30 minutes: cara was moved there. With `inside`,
/// ana is in it too, and its Channel info is open.
fn afk_view(view: &mut View, inside: bool) {
    let mut away = voice_row("away", "Away", false);
    if let Row::Voice {
        details, can_speak, ..
    } = &mut away
    {
        details.afk = Some(30);
        details.screenshare = false;
        *can_speak = false;
    }
    let mut den = voice_row("den", "Den", false);
    if let Row::Voice { details, .. } = &mut den {
        details.has_password = true;
    }
    view.channels = Arc::new(vec![
        voice_row("lobby", "Lobby", true),
        voice_row("gaming", "Gaming", false),
        den,
        away,
    ]);
    view.community.server.features.push("channel.afk".into());
    *view.voice.share = Default::default();
    let (ana, cara) = if inside {
        (Some("away"), Some("away"))
    } else {
        (Some("lobby"), Some("away"))
    };
    view.members = Arc::new(vec![
        member(ANA, "ana", ana),
        member(BEN, "ben", Some("lobby")),
        member(CARA, "cara", cara),
    ]);
    view.voice.speaking = Vec::new();
    if inside {
        view.voice.channel = Some("away".into());
        view.text.channel = Some("away".into());
        view.text.messages = Arc::new(Vec::new());
    }
}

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

/// Modes Server (90 to 107) as its channels stood at reference `stage`:
/// the spec built them up as it went (90 has only Lobby and Gaming, 94 adds
/// lore, 96 Duo, 98 files-room). ana and ben in Lobby, ana an admin.
fn modes_view(me: u64, stage: u32) -> View {
    let mut view = server_view();
    let mut duo = voice_row("duo", "Duo", false);
    if let Row::Voice { details, .. } = &mut duo {
        details.user_limit = 1;
    }
    let mut lore = text_row("lore", None);
    if let Row::Text { details, .. } = &mut lore {
        details.description = "House rules: be kind.\nWiki: https://wiki.example.com/raids (read it).\nMap\nhttps://pictures.example.com/map.png\njavascript:alert(1)".into();
    }
    // (row, the stage it first appears at)
    let rows: Vec<(Row, u32)> = vec![
        (text_row("strats", None), 92),
        (text_row("old-news", None), 93),
        (text_row("order-a", None), 93),
        (text_row("order-b", None), 93),
        (text_row("order-c", None), 93),
        (lore, 94),
        (text_row("files-room", None), 98),
        (voice_row("lobby", "Lobby", true), 0),
        (voice_row("gaming", "Gaming", false), 0),
        (voice_row("order-v", "order-v", false), 93),
        (duo, 96),
        (category("raids", "Raids", "emoji_events"), 91),
        (text_row("raid-chat", Some("raids")), 91),
        (category("scrims", "Scrim nights", "sports_esports"), 93),
        (text_row("scrim-chat", Some("scrims")), 93),
        (category("zone", "Drag zone", "folder"), 93),
        (text_row("zoned", Some("zone")), 93),
        (text_row("other-z", Some("zone")), 93),
    ];
    view.channels = Arc::new(
        rows.into_iter()
            .filter(|(_, at)| *at <= stage)
            .map(|(r, _)| r)
            .collect(),
    );
    view.members = Arc::new(vec![
        member(ANA, "ana", Some("lobby")),
        member(BEN, "ben", Some("lobby")),
    ]);
    view.community.server.name = "Modes Server".into();
    view.community.server.id = "modes".into();
    view.community
        .server
        .features
        .extend(["channel.limit".into(), "channel.description".into()]);
    view.text.messages = Arc::new(Vec::new());
    view.voice.speaking = vec![ANA];
    view.community.quality.clear();
    make_admin(&mut view, ANA);
    as_me(&mut view, me);
    log_badge(&mut view, 4);
    view
}

/// Who is online and where, and who is talking: the reference's sidebar.
fn people(view: &mut View, list: &[(u64, &str, Option<&str>)], speaking: &[u64]) {
    let admins: Vec<u64> = view
        .members
        .iter()
        .filter(|m| m.admin)
        .map(|m| m.id)
        .collect();
    view.members = Arc::new(
        list.iter()
            .map(|(id, name, channel)| {
                let mut m = member(*id, name, *channel);
                if admins.contains(id) {
                    m.admin = true;
                    m.roles = vec!["admin".into()];
                }
                m
            })
            .collect(),
    );
    view.voice.speaking = speaking.to_vec();
}

/// Signs the view in as `me`: their standing, and which messages are theirs.
/// Only an admin keeps the admin standing `make_admin` gave.
/// People with nicknames and statuses: ana (Wren, away with a message and
/// a status), eve (Captain, a long status), dana (a server emoji) and fay,
/// offline, with a nickname.
fn nicknamed_view() -> View {
    use invid_core::status::CustomStatus;
    let mut view = super::fixtures::members_view();
    make_admin(&mut view, ANA);
    for feature in ["member.nickname", "member.status"] {
        view.community.server.features.push(feature.into());
    }
    view.community.emojis = vec![invid_core::community::Emoji {
        id: "e1".into(),
        name: "topkek".into(),
    }];
    let status = |text: &str, emoji: &str, until| {
        CustomStatus::new(text, Some(emoji).filter(|e| !e.is_empty()), until).unwrap_or_default()
    };
    let mine = status(
        "Playing ranked",
        "🎮",
        Some(super::session::now_ms() + 90 * 60_000),
    );
    view.community.status = mine.clone();
    let mut members = (*view.members).clone();
    for m in &mut members {
        match m.username.as_str() {
            "ana" => {
                m.nickname = Some("Wren".into());
                (m.away, m.away_message) = (true, "back in 5".into());
                m.status = mine.clone();
            }
            "eve" => {
                m.nickname = Some("Captain".into());
                m.status = status(
                    "Running the raid tonight, ask me for a spot before eight o'clock please",
                    "⚔️",
                    None,
                );
            }
            _ => m.status = status("Drawing", ":topkek:", None),
        }
    }
    view.members = Arc::new(members);
    if let Some(known) = &mut view.community.known {
        for k in known.iter_mut().filter(|k| k.name == "fay") {
            k.nickname = Some("Moss".into());
        }
    }
    let eve = view.members.iter().find(|m| m.username == "eve");
    view.community.info = eve.map(|m| MemberInfo {
        id: m.id,
        username: m.username.clone(),
        admin: false,
        channel_id: Some("lobby".into()),
        connected_ms: 8_000,
        idle_ms: 0,
        ping: Some(24),
        devices: Some(1),
        stats: None,
        version: None,
        os: None,
    });
    view
}

/// Ben in Lobby with ana and cara, where he may record.
fn recording_view(state: &str) -> View {
    let mut view = server_view();
    let mut members = (*view.members).clone();
    members.push(member(CARA, "cara", Some("lobby")));
    for m in &mut members {
        m.recording = match state {
            "record-own" => m.id == BEN,
            "record-other" => m.id == ANA,
            _ => false,
        };
        m.priority = state == "priority-speaker" && m.id == ANA;
    }
    view.members = Arc::new(members);
    let server = &mut view.community.server;
    server
        .features
        .extend(["voice.record", "voice.priority"].map(String::from));
    let recording = &mut view.voice.recording;
    recording.can = state != "record-other";
    recording.since = (state == "record-own").then(std::time::Instant::now);
    view.voice.speaking = vec![ANA];
    let who = match state {
        "record-own" => (BEN, "ben"),
        _ => (ANA, "ana"),
    };
    if matches!(state, "record-own" | "record-other") {
        let log = Arc::make_mut(&mut view.board.log.entries);
        log.push_back(super::fixtures::log_entry(
            3,
            invid_core::moderation::LogKind::Status,
            "radio_button_checked",
            Some(who),
            "started recording in Lobby",
        ));
    }
    view
}

/// The whisper lists of [`whisper_view`]'s server, by id, name and keys.
pub const WHISPER_LISTS: [(&str, &str, &str); 3] = [
    ("leads", "Raid leads", "F6"),
    ("raiders", "Raiders", "F7"),
    ("gaming", "Gaming channel", ""),
];

/// Ben in Lobby with ana, on a server with whispers: cara and eli are in
/// Gaming, eli with an app that has none, dana is in no channel.
pub fn whisper_view(state: &str) -> View {
    let mut view = server_view();
    let mut members = (*view.members).clone();
    members.push(member(CARA, "cara", Some("gaming")));
    members.push(member(4, "dana", None));
    members.push(member(6, "eli", Some("gaming")));
    for m in &mut members {
        if m.username != "eli" {
            m.caps = vec!["whisper".into()];
        }
        if matches!(m.username.as_str(), "cara" | "dana" | "eli") {
            m.roles = vec!["raider".into()];
        }
    }
    view.members = Arc::new(members);
    let community = &mut view.community;
    community.server.features.push("voice.whisper".into());
    community.roles.push(Role {
        id: "raider".into(),
        name: "Raider".into(),
        colour: Some("#7fb0f0".into()),
        position: 1,
        permissions: Vec::new(),
        mentionable: false,
        hoist: false,
    });
    view.voice.speaking = Vec::new();
    let whisper = &mut view.voice.whisper;
    (whisper.offered, whisper.can) = (true, true);
    if matches!(state, "whisper-own" | "whisper-both") {
        whisper.to = Some("leads".into());
    }
    if matches!(state, "whisper-other" | "whisper-both") {
        whisper.from = vec![CARA];
    }
    view
}

fn as_me(view: &mut View, me: u64) {
    view.board.standing.me = me;
    let admin = view.members.iter().any(|m| m.id == me && m.admin);
    if !admin {
        let s = &mut view.board.standing;
        s.admin = false;
        s.permissions = Vec::new();
        s.roles = Vec::new();
        view.text.can_manage = false;
        view.text.can_create = false;
    }
    let mut messages = (*view.text.messages).clone();
    for m in &mut messages {
        m.mine = m.author_id == me;
    }
    view.text.messages = Arc::new(messages);
}

/// Good connections for `who`: their signal bars.
fn signal_bars(view: &mut View, who: &[u64]) {
    for id in who {
        view.community.quality.insert(
            *id,
            invid_core::community::Quality {
                ping: Some(24),
                loss: Some(0.),
            },
        );
    }
}

/// `n` server log entries since the log was last open: the badge on the
/// header's "more" button.
pub(super) fn log_badge(view: &mut View, n: u64) {
    let mut entries = std::collections::VecDeque::new();
    for seq in 1..=n {
        entries.push_back(super::fixtures::log_entry(
            seq,
            invid_core::moderation::LogKind::Moves,
            "swap_horiz",
            Some((BEN, "ben")),
            "joined Lobby",
        ));
    }
    view.board.log.entries = Arc::new(entries);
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
    make_admin(&mut view, ANA);
    as_me(&mut view, me);
    view.voice.speaking = vec![ANA];
    log_badge(&mut view, 2);
    view
}

fn live(view: View, phase: Option<Phase>) -> Live {
    Live::fixture(Some(view), phase)
}

fn outage_ended(why: Ended) -> EndedAt {
    EndedAt {
        name: "Outage Server".into(),
        address: "127.0.0.1:37589".into(),
        why,
        quiet: false,
        voice: false,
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
        display: name.into(),
        // 7:48 AM today, as the references show.
        created_at: {
            let now = super::session::now_ms();
            now - now % 86_400_000 + (7 * 60 + 48) * 60_000
        },
    }
}

fn files(view: &mut View, channel: &str, list: Vec<ChannelFile>) {
    view.voice.files = Some(Box::new(invid_core::file_list::FilesView {
        channel: channel.into(),
        error: None,
        files: Some(ChannelFiles {
            files: list,
            limit: FileLimit {
                max_bytes: Some(1_048_576.),
                enabled: true,
            },
        }),
    }));
}

/// The session for a scene, or None for a state this module does not add.
pub fn session(state: &str, cx: &mut App) -> Option<Entity<VoiceSession>> {
    let asked = state;
    let state = match state {
        "voice-search"
        | "voice-search-results"
        | "voice-search-matches"
        | "voice-pins-captions"
        | "voice-threads"
        | "voice-threads-open"
        | "voice-thread-found"
        | "voice-threads-archived"
        | "voice-threads-archived-empty" => "voice-log",
        "voice-search-menu" | "voice-search-from" | "voice-search-name" => "polish-channel-info",
        "voice-header-menu" => "voice-elsewhere",
        other => other,
    };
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
    let lobby = Some("lobby");
    let (saved, live_now, ended) = match state {
        "voice-watch-join" | "share-card" | "share-card-two" | "share-and-watch-cards" => {
            (fns(), Some(live(cards_view(state), None)), None)
        }
        "voice-watch"
        | "voice-watch-queue"
        | "voice-watch-viewer"
        | "voice-watch-menu"
        | "voice-watch-stop"
        | "voice-watch-handed"
        | "both-watch-large"
        | "both-share-large"
        | "voice-watch-small"
        | "voice-watch-small-no-chat"
        | "voice-watch-blocked"
        | "voice-watch-blocked-viewer"
        | "voice-watch-empty"
        | "voice-watch-empty-viewer"
        | "voice-watch-webview2"
        | "voice-watch-live"
        | "voice-watch-offline"
        | "both-share-twitch"
        | "both-watch-blocked"
        | "both-share-failed" => (fns(), Some(live(watch_scene_view(state), None)), None),
        "share-viewers"
        | "share-volume"
        | "share-full"
        | "share-pip"
        | "share-waiting"
        | "share-failed"
        | "share-pip-failed"
        | "share-sharing-viewers"
        | "voice-share-reduced"
        | "voice-watching-lossy"
        | "voice-unstable"
        | "channel-password"
        | "channel-password-form"
        | "voice-afk"
        | "voice-afk-menu"
        | "voice-afk-menu-on"
        | "voice-afk-form" => {
            let mut view = share_view();
            as_me(&mut view, ANA);
            if state.starts_with("voice-afk") {
                afk_view(&mut view, state == "voice-afk");
                if state != "voice-afk" {
                    make_admin(&mut view, ANA);
                }
            }
            match state {
                "share-volume" => {
                    let mut audio = (*view.voice.audio).clone();
                    audio.set_share_volume(BEN, 1.5);
                    view.voice.audio = audio.into();
                }
                "voice-unstable" => {
                    // Ana's own connection, as the server last measured it.
                    view.community.quality.insert(
                        ANA,
                        invid_core::community::Quality {
                            ping: Some(310),
                            loss: Some(7.),
                        },
                    );
                }
                "voice-watching-lossy" => {
                    // Ben's share arrives with 7% loss, late.
                    view.voice.share.arriving.insert(
                        BEN,
                        invid_core::share::Arriving {
                            fps: 24,
                            loss_tenths: 72,
                            delay_ms: 310,
                            keyframes_expired: 0,
                        },
                    );
                }
                "share-sharing-viewers" | "voice-share-reduced" => {
                    // Ana shares; ben and cara watch.
                    view.voice.share.sharers = Vec::new();
                    view.voice.share.watching = None;
                    view.voice.share.viewers.clear();
                    view.voice.share.viewers.insert(ANA, vec![BEN, CARA]);
                    view.voice.share.local = invid_core::share::Local::Sharing {
                        name: "Your screen".into(),
                        audio: false,
                    };
                    if state == "voice-share-reduced" {
                        // Chosen 1080p at 60 fps; her upload can't keep up.
                        view.voice.share.sending = Some(invid_core::share::Sending {
                            kbps: 900,
                            cap_kbps: 6_000,
                            fps: 15,
                            chosen_fps: 60,
                            height: 720,
                            source_height: 1080,
                            level: 3,
                            reason: Some(invid_core::share::Reduced::Upload),
                            largest_keyframe: 120_000,
                            trouble: None,
                        });
                    }
                }
                "channel-password" => {
                    view.voice.share = Default::default();
                }
                "channel-password-form" => {
                    view.voice.share = Default::default();
                    make_admin(&mut view, ANA);
                }
                _ => {}
            }
            (fns(), Some(live(view, None)), None)
        }
        "mention-composer" | "mention-card" => {
            let mut view = nicknamed_view();
            view.community.roles.push(invid_core::community::Role {
                id: "raid".into(),
                name: "Raiders".into(),
                colour: None,
                position: 1,
                permissions: Vec::new(),
                mentionable: true,
                hoist: false,
            });
            view.text.messages = Arc::new(vec![
                message(20, (EVE, "eve"), "who is in tonight?", 9, false),
                message(
                    21,
                    (ANA, "ana"),
                    "me, and ask <@5> about the last spot. <@&raid> be on at 8, **<@6> too**",
                    8,
                    false,
                ),
            ]);
            as_me(&mut view, ANA);
            (fns(), Some(live(view, None)), None)
        }
        "nickname-members"
        | "nickname-member-menu"
        | "nickname-client-info"
        | "nickname-card"
        | "nickname-dialog"
        | "nickname-dialog-long"
        | "status-menu"
        | "status-editor"
        | "status-editor-new"
        | "status-emoji" => {
            let mut view = nicknamed_view();
            if state == "status-editor-new" {
                view.community.status = None;
            }
            (fns(), Some(live(view, None)), None)
        }
        "invite-join-first" => (Vec::new(), None, None),
        "record-menu" | "record-own" | "record-other" | "record-refused" | "record-saved"
        | "priority-speaker" => (fns(), Some(live(recording_view(state), None)), None),
        s if s.starts_with("whisper-") => (fns(), Some(live(whisper_view(state), None)), None),
        s if s.starts_with("invite-") => {
            let mut view = invites_view(
                if state.starts_with("invite-made")
                    || matches!(state, "invite-list" | "invite-revoke")
                {
                    invites_made()
                } else {
                    Vec::new()
                },
            );
            if state == "invite-list" {
                // Someone who only makes invites has no Server settings to
                // list them in.
                let standing = &mut view.board.standing;
                standing.admin = false;
                standing.permissions = vec!["invite.create".into()];
            }
            if state == "invite-made-local"
                && let Some(reached) = &mut view.community.reached
            {
                reached.host = "192.168.1.20".into();
            }
            (fns(), Some(live(view, None)), None)
        }
        "voice-member-menu"
        | "voice-client-info"
        | "voice-client-info-self"
        | "voice-client-info-long"
        | "voice-files"
        | "voice-holding-member"
        | "voice-settings-capture"
        | "voice-settings-hotkeys" => {
            let mut view = server_view();
            make_admin(&mut view, ANA);
            as_me(&mut view, ANA);
            match state {
                "voice-member-menu"
                | "voice-holding-member"
                | "voice-settings-capture"
                | "voice-settings-hotkeys" => {
                    // Ana had server-muted ben and asked where he went.
                    let mut members = (*view.members).clone();
                    for m in members.iter_mut().filter(|m| m.id == BEN) {
                        m.server_muted = state == "voice-member-menu";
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
                    if state == "voice-member-menu" {
                        view.voice.speaking = vec![ANA];
                        log_badge(&mut view, 11);
                    } else if state.starts_with("voice-settings") {
                        // 28 and 29: both talking, the filters off and a
                        // 300 ms release.
                        view.voice.speaking = vec![ANA, BEN];
                        log_badge(&mut view, 10);
                        let audio = &mut view.voice.audio;
                        audio.sensitivity = -45;
                        audio.voice_release_ms = 300;
                        audio.noise_suppression = false;
                        audio.echo_cancellation = false;
                    } else {
                        view.voice.speaking = vec![BEN];
                        log_badge(&mut view, 10);
                    }
                }
                "voice-files" => {
                    // Ana, not an admin: ben's file has no Delete.
                    let mut members = (*view.members).clone();
                    for m in members.iter_mut() {
                        m.admin = false;
                        m.roles.clear();
                    }
                    view.members = Arc::new(members);
                    as_me(&mut view, ANA);
                    view.voice.speaking = vec![ANA];
                    log_badge(&mut view, 5);
                    files(
                        &mut view,
                        "lobby",
                        vec![file("tuesday demo.txt", 8_500, (BEN, "ben"))],
                    );
                }
                _ => {
                    log_badge(&mut view, 6);
                    let own = state == "voice-client-info-self";
                    let long = state == "voice-client-info-long";
                    if own {
                        // Listed under Settings, Devices.
                        view.community.security.own_devices = [
                            ("a", 1_764_000_000_000, false),
                            ("b", 1_797_000_000_000, true),
                        ]
                        .map(
                            |(id, created_at, current)| invid_core::community::OwnDevice {
                                device_id: id.into(),
                                created_at,
                                current,
                            },
                        )
                        .into();
                    }
                    view.community.info = Some(MemberInfo {
                        id: if own { ANA } else { BEN },
                        username: if own { "ana" } else { "ben" }.into(),
                        admin: false,
                        channel_id: Some("lobby".into()),
                        connected_ms: 8_000,
                        idle_ms: 0,
                        ping: Some(0),
                        devices: Some(1),
                        stats: Some(MediaStats {
                            bytes_sent: 155_648,
                            bytes_received: 188_416,
                            // 17.7 KB/s, in 1.0.0's 1024-byte kilobytes.
                            rate_sent: 18_125.,
                            rate_received: 18_125.,
                            loss_sent: 0.,
                            loss_received: if long { 12.5 } else { 0.4 },
                            voice_bitrate: 64_000,
                        }),
                        version: Some(if long {
                            "1.13.0-preview.20261228.1234567".into()
                        } else {
                            "1.13.0".into()
                        }),
                        os: Some(if long {
                            "Red Hat Enterprise Linux for Scientific Computing Workstation 9."
                                .into()
                        } else {
                            "Windows 11 24H2".into()
                        }),
                    });
                }
            }
            (fns(), Some(live(view, None)), None)
        }
        "voice-kicked" => (
            fns(),
            None,
            Some(EndedAt {
                name: "Friday Night Squad".into(),
                address: "127.0.0.1:44531".into(),
                why: Ended::Kicked("afk".into()),
                quiet: false,
                voice: true,
            }),
        ),
        "voice-roles" | "voice-roles-no-colour" | "voice-member-roles" => {
            // Friday Night Squad, with cara in Lobby too.
            let mut view = server_view();
            let mut members = (*view.members).clone();
            members.push(member(CARA, "cara", Some("lobby")));
            view.members = Arc::new(members);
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
            if state != "voice-member-roles" {
                view.community
                    .roles
                    .push(role("regular", "Regular", None, 1, false));
            }
            make_admin(&mut view, ANA);
            as_me(&mut view, ANA);
            let mut members = (*view.members).clone();
            for m in members.iter_mut().filter(|m| m.id == BEN) {
                m.roles = vec!["moderator".into()];
            }
            view.members = Arc::new(members);
            (fns(), Some(live(view, None)), None)
        }
        "voice-create-category"
        | "voice-audio-mode"
        | "voice-category-member"
        | "voice-category-folded"
        | "voice-channel-drag"
        | "polish-drag-line-up"
        | "voice-channel-info"
        | "voice-channel-description"
        | "voice-channel-full"
        | "voice-log"
        | "voice-log-server"
        | "voice-log-kept"
        | "voice-log-kept-menu"
        | "voice-log-kept-clear"
        | "voice-spelling"
        | "voice-spelling-menu"
        | "voice-composer-formatting"
        | "voice-composer-formatting-off"
        | "voice-files-uploading"
        | "voice-files-finishing"
        | "voice-files-queued"
        | "voice-files-failed"
        | "voice-bar-menu"
        | "voice-share-popover"
        | "voice-sharing"
        | "voice-share-picker"
        | "voice-share-from-picker"
        | "voice-share-ended"
        | "voice-old-server" => {
            let (me, stage) = match state {
                "voice-create-category" | "voice-audio-mode" => (ANA, 90),
                "voice-category-member" => (BEN, 91),
                "voice-category-folded" => (ANA, 92),
                "voice-channel-drag" | "polish-drag-line-up" => (ANA, 93),
                "voice-channel-info" => (ANA, 94),
                "voice-channel-description" => (BEN, 94),
                "voice-channel-full" => (CARA, 96),
                "voice-log"
                | "voice-log-server"
                | "voice-log-kept"
                | "voice-log-kept-menu"
                | "voice-log-kept-clear"
                | "voice-spelling"
                | "voice-spelling-menu"
                | "voice-composer-formatting"
                | "voice-composer-formatting-off" => (ANA, 96),
                "voice-files-uploading"
                | "voice-files-finishing"
                | "voice-files-queued"
                | "voice-files-failed"
                | "voice-bar-menu" => (BEN, 98),
                "voice-share-popover" | "voice-sharing" | "voice-share-from-picker" => (BEN, 98),
                _ => (ANA, 98),
            };
            let mut view = modes_view(me, stage);
            match state {
                "voice-audio-mode" => {
                    let mut lobby = voice_row("lobby", "Lobby", true);
                    if let Row::Voice { details, .. } = &mut lobby {
                        details.audio_mode = Some(invid_core::sidebar::ChannelAudio::Voice);
                    }
                    view.channels = Arc::new(vec![lobby]);
                }
                "voice-category-member" => {
                    // The text channels came later; raid-chat is in Raids.
                    view.channels = Arc::new(vec![
                        voice_row("lobby", "Lobby", true),
                        voice_row("gaming", "Gaming", false),
                        category("raids", "Raids", "emoji_events"),
                        text_row("raid-chat", Some("raids")),
                    ]);
                    log_badge(&mut view, 2);
                }
                "voice-category-folded" => view.text.channel = Some("strats".into()),
                "voice-channel-description" => {
                    view.text.channel = Some("lore".into());
                    view.voice.speaking = Vec::new();
                    log_badge(&mut view, 2);
                }
                "voice-channel-full" => {
                    people(
                        &mut view,
                        &[
                            (ANA, "ana", lobby),
                            (CARA, "cara", lobby),
                            (BEN, "ben", Some("duo")),
                        ],
                        &[],
                    );
                    as_me(&mut view, CARA);
                    // cara was talking as she tried Duo.
                    view.voice.talking = true;
                    view.text.channel = Some("duo".into());
                    view.voice.channel = Some("lobby".into());
                    log_badge(&mut view, 3);
                }
                "voice-log-server"
                | "voice-log-kept"
                | "voice-log-kept-menu"
                | "voice-log-kept-clear"
                | "voice-spelling"
                | "voice-spelling-menu"
                | "voice-composer-formatting"
                | "voice-composer-formatting-off" => {
                    people(
                        &mut view,
                        &[(ANA, "ana", lobby), (BEN, "ben", None)],
                        &[ANA],
                    );
                    view.board.log.entries = Arc::new(super::fixtures::server_log());
                }
                "voice-log" => {
                    people(
                        &mut view,
                        &[(ANA, "ana", lobby), (BEN, "ben", None)],
                        &[ANA],
                    );
                    // 97-voice-log-filters: People and Status hidden, so
                    // three moves show.
                    use invid_core::moderation::LogKind;
                    let lines = [
                        (LogKind::People, "link", None, "Connected to Modes Server"),
                        (
                            LogKind::Moves,
                            "swap_horiz",
                            Some((ANA, "ana")),
                            "joined Lobby",
                        ),
                        (
                            LogKind::People,
                            "person_add",
                            Some((BEN, "ben")),
                            "connected",
                        ),
                        (
                            LogKind::Moves,
                            "swap_horiz",
                            Some((BEN, "ben")),
                            "joined Lobby",
                        ),
                        (LogKind::Status, "schedule", Some((BEN, "ben")), "is away"),
                        (LogKind::Moves, "logout", Some((BEN, "ben")), "left Lobby"),
                    ];
                    let entries: std::collections::VecDeque<_> = lines
                        .into_iter()
                        .enumerate()
                        .map(|(seq, (kind, icon, who, text))| {
                            super::fixtures::log_entry(seq as u64 + 1, kind, icon, who, text)
                        })
                        .collect();
                    view.board.log.entries = Arc::new(entries);
                }
                "voice-files-uploading"
                | "voice-files-finishing"
                | "voice-files-queued"
                | "voice-files-failed" => {
                    people(&mut view, &[(BEN, "ben", lobby)], &[BEN]);
                    let list = if state == "voice-files-failed" {
                        vec![file("notes.txt", 1_300, (BEN, "ben"))]
                    } else {
                        Vec::new()
                    };
                    files(&mut view, "files-room", list);
                    log_badge(&mut view, if state == "voice-files-failed" { 3 } else { 2 });
                }
                "voice-bar-menu" | "voice-share-popover" | "voice-sharing" => {
                    let speaking: &[u64] = match state {
                        "voice-bar-menu" => &[BEN],
                        "voice-share-popover" => &[CARA],
                        _ => &[BEN, CARA],
                    };
                    people(
                        &mut view,
                        &[(BEN, "ben", lobby), (CARA, "cara", lobby)],
                        speaking,
                    );
                    if state == "voice-sharing" {
                        view.voice.share.local = invid_core::share::Local::Sharing {
                            name: "Your screen".into(),
                            audio: false,
                        };
                    }
                }
                "voice-share-picker" => {
                    people(
                        &mut view,
                        &[(ANA, "ana", lobby), (BEN, "ben", lobby)],
                        &[BEN],
                    );
                    // 104 was taken on Windows: two windows to pick from.
                    let window = |id: &str, name: &str, detail: &str| invid_core::share::Source {
                        id: id.into(),
                        kind: invid_core::share::Kind::Window,
                        name: name.into(),
                        detail: detail.into(),
                    };
                    let mut sources = invid_core::share::Sources {
                        screens: vec![
                            window("raid", "Raid planner", "planner.exe"),
                            window("notes", "Patch notes", "notepad.exe"),
                        ],
                        // That Windows could not send a window's sound.
                        audio: false,
                        ..Default::default()
                    };
                    for id in ["raid", "notes"] {
                        sources
                            .thumbnails
                            .insert(id.into(), Arc::from(id.as_bytes()));
                    }
                    view.voice.share.sources = Some(sources);
                }
                "voice-share-from-picker" => {
                    view.voice.speaking = Vec::new();
                    view.voice.share.sharers = vec![ANA];
                    view.voice.share.watching = Some(ANA);
                    log_badge(&mut view, 2);
                }
                "voice-share-ended" => view.voice.speaking = vec![ANA, BEN],
                "voice-old-server" => {
                    people(&mut view, &[(ANA, "ana", lobby)], &[ANA]);
                    log_badge(&mut view, 2);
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
                "polish-drag-line-up" => view.voice.speaking = vec![BEN],
                _ => {}
            }
            let saved = if matches!(
                state,
                "voice-create-category"
                    | "voice-category-folded"
                    | "voice-channel-info"
                    | "voice-log"
                    | "voice-log-server"
                    | "voice-log-kept"
                    | "voice-log-kept-menu"
                    | "voice-log-kept-clear"
                    | "voice-spelling"
                    | "voice-spelling-menu"
                    | "voice-composer-formatting"
                    | "voice-composer-formatting-off"
                    | "voice-share-ended"
                    | "voice-old-server"
                    | "voice-channel-drag"
                    | "polish-drag-line-up"
            ) {
                fns()
            } else {
                modes()
            };
            (saved, Some(live(view, None)), None)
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
            Some(outage_ended(Ended::Password(super::model::Asked::Wrong))),
        ),
        "vstate-invite-over" => (
            outage(),
            None,
            Some(outage_ended(Ended::Password(
                super::model::Asked::InviteOver,
            ))),
        ),
        "voice-elsewhere" => {
            let mut view = outage_view();
            let mut ana = member(ANA, "ana", Some("lobby"));
            ana.muted = true;
            ana.devices = 2;
            view.members = Arc::new(vec![ana]);
            view.voice.channel = None;
            view.voice.speaking = Vec::new();
            view.voice.muted = true;
            view.community.elsewhere = Some("lobby".into());
            let device = invid_core::voice::VOICE_DEVICE.to_owned();
            view.community.server.features.push(device);
            (outage(), Some(live(view, None)), None)
        }
        "vstate-voice-offline" => {
            let mut view = outage_view();
            view.community.service = Service::Stopped;
            view.members = Arc::new(vec![member(ANA, "ana", None)]);
            view.voice.channel = None;
            view.voice.speaking = Vec::new();
            view.community.quality.clear();
            log_badge(&mut view, 4);
            let mut waiting = message(30, (ANA, "ana"), "", 6, false);
            waiting.content = Content::Waiting;
            view.text.messages = Arc::new(vec![waiting]);
            (outage(), Some(live(view, None)), None)
        }
        "polish-badge-1"
        | "polish-badge-2-digits"
        | "polish-badge-99"
        | "polish-category-edit"
        | "polish-category-image"
        | "polish-channel-info"
        | "polish-voice-people" => {
            let mut view = polish_view(ANA);
            match state {
                "polish-badge-1" | "polish-badge-2-digits" | "polish-badge-99" => {
                    // Before ana was made an admin; only log-other then.
                    view.channels = Arc::new(vec![
                        text_row("log-other", None),
                        voice_row("lobby", "Lobby", true),
                        voice_row("gaming", "Gaming", false),
                    ]);
                    let two = state != "polish-badge-1";
                    people(
                        &mut view,
                        &[
                            (ANA, "ana", lobby),
                            (BEN, "ben", Some(if two { "lobby" } else { "gaming" })),
                        ],
                        if two { &[ANA, BEN] } else { &[] },
                    );
                    let mut members = (*view.members).clone();
                    for m in &mut members {
                        m.admin = false;
                        m.roles.clear();
                    }
                    view.members = Arc::new(members);
                    as_me(&mut view, ANA);
                    view.text.channel = Some("log-other".into());
                    view.text.messages = Arc::new(Vec::new());
                    log_badge(
                        &mut view,
                        match state {
                            "polish-badge-1" => 1,
                            "polish-badge-2-digits" => 10,
                            _ => 120,
                        },
                    );
                }
                "polish-voice-people" => {
                    log_badge(&mut view, 4);
                }
                _ => {
                    people(&mut view, &[(ANA, "ana", lobby)], &[ANA]);
                    if state == "polish-channel-info" {
                        view.voice.speaking = Vec::new();
                    }
                    if matches!(state, "polish-category-image" | "polish-category-edit") {
                        view.community
                            .category_images
                            .insert("iconic".into(), ICONIC_PICTURE.into());
                    }
                }
            }
            (modes(), Some(live(view, None)), None)
        }
        "voice-stress" | "voice-stress-scroll" => {
            // No reference: 500 people, 1000 messages, long and
            // right-to-left names, for overlap and scrolling.
            let mut view = server_view();
            let names = [
                "ana",
                "a_name_that_is_as_long_as_allowed",
                "مستخدم_بإسم_طويل_جدا_جدا",
                "שם_משתמש_ארוך",
                "Zoë-Ångström",
            ];
            let channels = ["lobby", "gaming"];
            let mut members = Vec::new();
            for i in 0..500u64 {
                let name = format!("{}{}", names[(i % 5) as usize], i);
                let channel = (i % 3 != 0).then(|| channels[(i % 2) as usize]);
                let mut m = member(i + 1, &name, channel);
                m.muted = i % 7 == 0;
                m.away = i % 11 == 0;
                members.push(m);
            }
            view.members = Arc::new(members);
            let bodies = [
                "short one",
                "a longer message that wraps across the line because it keeps going with more words than fit in one row of the chat at this width",
                "مرحبا بالجميع، هذه رسالة باللغة العربية تمتد على أكثر من سطر لنرى كيف تلتف الكلمات من اليمين إلى اليسار",
                "שלום לכולם, זו הודעה בעברית",
                "mixed עברית and English and عربي in one line",
            ];
            let mut messages = Vec::new();
            for i in 0..1000u64 {
                let author = (i % 500) + 1;
                let name = format!("{}{}", names[(author - 1) as usize % 5], author - 1);
                messages.push(message(
                    1000 + i,
                    (author, &name),
                    bodies[(i % 5) as usize],
                    1000 - i,
                    i % 13 == 0,
                ));
            }
            view.text.messages = Arc::new(messages);
            as_me(&mut view, 1);
            (fns(), Some(live(view, None)), None)
        }
        "voice-plus-menu" | "voice-poll-create" | "voice-poll-open" | "voice-poll-results"
        | "voice-poll-voters" | "voice-note-message" | "viewer-paging" => {
            (fns(), Some(live(poll_view(state), None)), None)
        }
        "voice-two-servers" => (fns(), Some(live(server_view(), None)), None),
        "voice-chat-formatting" => (fns(), Some(live(formatting_view(), None)), None),
        "voice-code-copy" => (fns(), Some(live(code_view(), None)), None),
        "voice-link-preview" | "voice-link-preview-composer" => {
            (fns(), Some(live(link_preview_view(state), None)), None)
        }
        s if s.starts_with("voice-bot")
            || s.starts_with("voice-slash")
            || s == "voice-command-again" =>
        {
            (fns(), Some(live(bots_view(state), None)), None)
        }
        s if s.starts_with("voice-webhook") => (fns(), Some(live(webhook_view(state), None)), None),
        s if s.starts_with("voice-play-") => {
            (fns(), Some(live(play_links_view(state), None)), None)
        }
        "voice-jump" => (fns(), Some(live(jump_view(), None)), None),
        "voice-image-sending" | "voice-image-failed" => (
            fns(),
            Some(live(super::fixtures::server_view(), None)),
            None,
        ),
        "voice-custom-emoji" | "voice-emoji-suggestions" => {
            // No 1.0.0 reference: the server's own emoji in text, alone
            // (large), in a reaction and in the picker.
            let mut view = server_view();
            view.community.emojis = vec![
                invid_core::community::Emoji {
                    id: "e1".into(),
                    name: "party".into(),
                },
                invid_core::community::Emoji {
                    id: "e2".into(),
                    name: "gg".into(),
                },
            ];
            let mut said = message(40, (ANA, "ana"), "that was :party: :gg: everyone", 3, false);
            said.reactions = vec![(":party:".into(), 2, false), ("👍".into(), 1, false)];
            said.reactors = vec![vec![ANA, BEN], vec![BEN]];
            let alone = message(41, (BEN, "ben"), ":party:", 2, false);
            let unknown = message(42, (BEN, "ben"), "and :nothere: stays text", 1, false);
            view.text.messages = Arc::new(vec![said, alone, unknown]);
            (fns(), Some(live(view, None)), None)
        }
        "polish-reply-file" | "polish-reply-picture" => {
            let mut view = polish_view(BEN);
            view.channels = Arc::new(vec![
                voice_row("lobby", "Lobby", true),
                voice_row("gaming", "Gaming", false),
            ]);
            let mut members = (*view.members).clone();
            for m in &mut members {
                m.admin = false;
                m.roles.clear();
            }
            view.members = Arc::new(members);
            as_me(&mut view, BEN);
            view.text.messages = Arc::new(super::fixtures::reply_messages(
                state == "polish-reply-file",
            ));
            log_badge(&mut view, 2);
            (modes(), Some(live(view, None)), None)
        }
        _ => return None,
    };
    let mut live_now = live_now;
    if let Some(view) = live_now.as_mut().and_then(|l| l.view.as_mut()) {
        if asked == "voice-pins-captions" {
            view.text.can_manage = true;
            let mut messages = super::fixtures::reply_messages(false);
            messages.retain(|m| m.id == 21);
            let mut multiple = messages[0].clone();
            multiple.id = 30;
            multiple.attachments = vec![multiple.attachments[0].clone(); 3];
            if let Content::Text { attachments, .. } = &mut multiple.content {
                *attachments = 3;
            }
            messages.push(multiple);
            view.text.pins = Some(Arc::new(messages));
        }
        view.text.can_create |= asked.starts_with("voice-threads");
        if asked.starts_with("voice-threads") {
            view.text.threads = Some(Default::default());
            view.text.archived = asked.starts_with("voice-threads-archived");
            if matches!(asked, "voice-threads-open" | "voice-threads-archived") {
                view.text.threads = Some(Arc::new(
                    [("Raid plans", false, 1), ("Match results", true, 12)]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (name, locked, count))| {
                            serde_json::from_value(serde_json::json!({
                                "id": format!("thread-{i}"), "name": name, "kind": "thread",
                                "parentId": view.text.channel, "originId": null,
                                "creatorId": ANA, "count": count, "locked": locked,
                                "archived": view.text.archived
                            }))
                            .expect("valid preview thread")
                        })
                        .collect(),
                ));
            }
        }
        if asked == "voice-thread-found" {
            let parent = view.text.channel.replace("thread-0".into());
            view.text.thread = serde_json::from_value(serde_json::json!({
                "id": "thread-0", "name": "Raid plans", "kind": "thread",
                "parentId": parent, "originId": null, "creatorId": ANA,
                "count": 12, "locked": false, "archived": false
            }))
            .ok();
            view.text.parent = parent;
            view.text.messages = Arc::new(vec![
                message(
                    70,
                    (ANA, "ana"),
                    "Raid starts at 8, meet in Lobby",
                    0,
                    false,
                ),
                message(71, (BEN, "ben"), "I can bring two more", 0, false),
                message(72, (ANA, "ana"), "Perfect, that makes ten", 0, false),
            ]);
        }
        if matches!(asked, "voice-search-results" | "voice-search-matches") {
            view.text.search = std::sync::Arc::new(invid_core::text::search::Status {
                query: if asked == "voice-search-matches" {
                    "in:lobby"
                } else {
                    "scrim from:ana in:lobby before:2026-12-01"
                }
                .into(),
                searched: 1240,
                channels: 3,
                done: true,
                results: if asked == "voice-search-matches" {
                    [
                        ("Meet in Lobby at 8", true, 0),
                        ("", true, 1),
                        ("", true, 3),
                        ("", false, 0),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(
                        |(i, (snippet, readable, attachments))| invid_core::text::search::Hit {
                            id: i as u64 + 1,
                            channel_id: "lobby".into(),
                            channel_name: "Lobby".into(),
                            thread: None,
                            author: "ana".into(),
                            author_id: ANA,
                            kind: Default::default(),
                            author_avatar: None,
                            created_at: 1_797_663_660_000,
                            pinned: false,
                            snippet: snippet.into(),
                            ranges: if i == 0 { vec![(8, 13)] } else { Vec::new() },
                            readable,
                            attachments,
                        },
                    )
                    .collect()
                } else {
                    Vec::new()
                },
                ..Default::default()
            });
        }
    }
    if let Some(view) = live_now.as_mut().and_then(|l| l.view.as_mut()) {
        // Whose signal bars the reference shows.
        let bars: &[u64] = match state {
            "voice-member-menu"
            | "voice-files"
            | "voice-client-info"
            | "voice-client-info-self"
            | "voice-client-info-long"
            | "voice-holding-member"
            | "voice-category-folded"
            | "voice-channel-drag"
            | "voice-channel-description"
            | "voice-share-picker"
            | "voice-share-from-picker"
            | "voice-share-ended"
            | "polish-badge-1"
            | "polish-badge-2-digits"
            | "polish-drag-line-up" => &[ANA, BEN],
            "voice-channel-full" => &[ANA, BEN, CARA],
            "voice-category-member" | "polish-reply-file" | "polish-reply-picture" => &[ANA],
            _ => &[],
        };
        view.community.quality.clear();
        signal_bars(view, bars);
    }
    let entity = cx.new(|cx| VoiceSession::fixture(saved, live_now, ended, cx));
    if state == "voice-two-servers" {
        entity.update(cx, |s, cx| {
            let study = "203.0.113.10:4443";
            let mut second = live(super::fixtures::study_view(), None);
            second.address = study.into();
            s.fixture_live(second);
            s.view_server(study, cx);
        });
    }
    if let Some(step) = invite_step(state) {
        let host = match state {
            "invite-offered-local" => "192.168.1.20",
            _ => RAID,
        };
        entity.update(cx, |s, _| {
            if state == "invite-offered-saved" {
                s.fixture_saved("Thursday Raiders", host);
            }
            s.fixture_link(invite_link(host), step);
        });
    }
    use invid_core::invite_link::LinkError;
    let finding = match state {
        "invite-finding" => Some(None),
        "invite-gone" => Some(Some(LinkError::Gone)),
        "invite-site-down" => Some(Some(LinkError::Unavailable)),
        _ => None,
    };
    if let Some(error) = finding {
        entity.update(cx, |s, _| s.fixture_finding(error));
    }
    Some(entity)
}

/// A press and release at one place.
fn click_at(x: f32, y: f32) -> gpui::ClickEvent {
    let position = point(px(x), px(y));
    gpui::ClickEvent::Mouse(gpui::MouseClickEvent {
        down: gpui::MouseDownEvent {
            position,
            ..Default::default()
        },
        up: gpui::MouseUpEvent {
            position,
            ..Default::default()
        },
    })
}

/// Presses and lets go of a mouse button once the scene has been drawn, for
/// what opens only by that.
#[cfg(feature = "preview")]
pub fn press_soon(
    position: gpui::Point<gpui::Pixels>,
    button: gpui::MouseButton,
    window: &mut Window,
) {
    window.on_next_frame(move |window, _| {
        window.refresh();
        window.on_next_frame(move |window, cx| {
            let down = gpui::MouseDownEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            };
            let up = gpui::MouseUpEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
            window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
        });
    });
}

/// Opens what a scene shows over the screen: a dialog, panel or menu.
pub fn arrange(state: &str, screen: &Entity<VoiceScreen>, window: &mut Window, cx: &mut App) {
    // A server's own pictures are kept by its address.
    let server = (screen.read(cx).session.read(cx)).viewed_address();
    let here = |key: &str| super::pictures::on_server(&server, key);
    use crate::ui::toast::{self, Toast};
    if state == "voice-connect-password" {
        screen.update(cx, |s, cx| {
            (s.fields.address).update(cx, |f, cx| f.set_value(&server, cx));
            (s.fields.password).update(cx, |f, cx| f.set_value("a password", cx));
        });
    }
    if state == "voice-members"
        || state.starts_with("polish-") && !state.starts_with("polish-badge")
    {
        // ana's picture: one dark red pixel.
        if let Some(red) = solid(32, 32, [0x14, 0x0c, 0x8b, 0xff]) {
            let chat = screen.read(cx).chat().clone();
            chat.update(cx, |c, cx| {
                c.fixture_picture(20, 0, red);
                cx.notify();
            });
        }
    }
    if state.starts_with("share-")
        || state.starts_with("both-")
        || matches!(
            state,
            "voice-share-reduced" | "voice-watching-lossy" | "voice-unstable"
        )
    {
        if matches!(
            state,
            "share-failed" | "share-pip-failed" | "both-share-failed"
        ) {
            super::stage::set_failure(BEN, Some("The video codec couldn't start."));
        } else if state != "share-waiting"
            && let Some(frame) = screen_frame()
        {
            super::stage::put(BEN, frame);
        }
        if let Some(frame) = solid(1280, 720, [0x50, 0x30, 0x20, 0xff]) {
            super::stage::put(ANA, frame);
        }
        let stage = screen.read(cx).chat().read(cx).panes.read(cx).stage.clone();
        match state {
            "share-full" => stage.update(cx, |s, cx| s.enter_full(BEN, window, cx)),
            "share-volume" => stage.update(cx, |s, cx| {
                s.point_at(BEN);
                cx.notify();
            }),
            "share-pip" | "share-pip-failed" => {
                stage.update(cx, |s, cx| s.pop_out(BEN, window, cx))
            }
            "share-sharing-viewers" => {
                let bar = screen.read(cx).bar().clone();
                bar.update(cx, |b, cx| b.open_share(window, cx));
            }
            "voice-share-reduced" => {
                let bar = screen.read(cx).bar().clone();
                bar.update(cx, |b, cx| {
                    b.open_share(window, cx);
                    if let Some(panel) = b.share_panel() {
                        panel.update(cx, |p, _| p.choose(1080, 60, false));
                    }
                });
            }
            "voice-unstable" => {
                let bar = screen.read(cx).bar().clone();
                bar.update(cx, |b, cx| {
                    b.fixture_unstable(invid_core::community::Quality {
                        ping: Some(310),
                        loss: Some(7.),
                    });
                    cx.notify();
                });
            }
            _ => {}
        }
    }
    if state == "channel-password" {
        screen.update(cx, |s, cx| {
            s.open_ask(
                Ask::Password {
                    server: "127.0.0.1:44531".into(),
                    channel: "den".into(),
                    error: Some("That password isn't right.".into()),
                },
                window,
                cx,
            )
        });
    }
    if state == "channel-password-form" {
        screen.update(cx, |s, cx| {
            s.open_ask(Ask::Channel("den".into()), window, cx)
        });
    }
    match state {
        "voice-afk" => screen.update(cx, |s, cx| {
            s.chat().update(cx, |c, cx| c.open_panel(Panel::Info, cx))
        }),
        "voice-watch"
        | "voice-watch-queue"
        | "voice-watch-viewer"
        | "voice-watch-menu"
        | "voice-watch-stop"
        | "voice-watch-handed"
        | "both-watch-large"
        | "both-share-large"
        | "voice-watch-small"
        | "voice-watch-small-no-chat"
        | "voice-watch-blocked"
        | "voice-watch-blocked-viewer"
        | "voice-watch-empty"
        | "voice-watch-empty-viewer"
        | "voice-watch-webview2"
        | "voice-watch-live"
        | "voice-watch-offline"
        | "both-share-twitch"
        | "both-watch-blocked"
        | "both-share-failed" => {
            let panes = screen.read(cx).chat().read(cx).panes.clone();
            if state == "voice-watch-small-no-chat" {
                panes.update(cx, |p, cx| p.choose_chat(false, cx));
            }
            if matches!(
                state,
                "both-share-large" | "both-watch-blocked" | "both-share-twitch"
            ) {
                panes.update(cx, |p, cx| p.make_large(super::model::Live::Share(BEN), cx));
            }
            let together = panes.read(cx).together.clone();
            together.update(cx, |t, cx| {
                match state {
                    "voice-watch-blocked" | "voice-watch-blocked-viewer" | "both-watch-blocked" => {
                        t.cant_play_for_preview(None, Some("youtube-150"), cx)
                    }
                    "voice-watch-webview2" => {
                        t.cant_play_for_preview(Some(super::model::NEEDS_WEBVIEW2), None, cx)
                    }
                    "voice-watch-offline" => {
                        t.cant_play_for_preview(None, Some("twitch-offline"), cx)
                    }
                    "voice-watch-empty" | "voice-watch-empty-viewer" => {}
                    // The preview has no player to say how long the item is.
                    _ => t.heard_for_preview(600_000, cx),
                }
                // The queue is closed in E1 and E3 to E7, though it fits;
                // E2 and F1 have it as it starts.
                if state != "voice-watch-queue" && !state.starts_with("both-") {
                    t.choose_queue_for_preview(false, cx);
                }
                match state {
                    "voice-watch-menu" => {
                        t.open_menu(false, window, cx);
                        crate::ui::context_menu::opened_by("watch-more", cx);
                    }
                    "voice-watch-stop" => t.ask_to_stop(cx),
                    _ => {}
                }
            });
        }
        "voice-afk-menu" | "voice-afk-menu-on" => screen.update(cx, |s, cx| {
            let on = if state == "voice-afk-menu" {
                "gaming"
            } else {
                "away"
            };
            let items = super::menus::channel_items(s, on, cx);
            crate::ui::context_menu::open(point(px(120.), px(200.)), items, window, cx);
        }),
        "voice-afk-form" => screen.update(cx, |s, cx| {
            s.open_ask(Ask::Channel("away".into()), window, cx)
        }),
        _ => {}
    }
    if matches!(state, "voice-stress" | "voice-stress-scroll") {
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.open_panel(Panel::Users, cx));
    }
    if state.starts_with("nickname-") || state.starts_with("status-") {
        let pictures = screen.read(cx).session.read(cx).pictures.clone();
        pictures.update(cx, |p, _| {
            p.insert(here("emoji:e1"), solid(32, 32, [0x2b, 0xb3, 0xf4, 0xff]))
        });
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.open_panel(Panel::Users, cx));
    }
    if state == "voice-stress-scroll" {
        stress_scroll(screen.clone(), window);
    }
    if state == "voice-custom-emoji" {
        let pictures = screen.read(cx).session.read(cx).pictures.clone();
        pictures.update(cx, |p, _| {
            p.insert(here("emoji:e1"), solid(32, 32, [0x2b, 0xb3, 0xf4, 0xff]));
            p.insert(here("emoji:e2"), solid(64, 32, [0x5e, 0xde, 0x4a, 0xff]));
        });
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| {
            c.emoji_menu(point(px(900.), px(420.)), window, cx)
        });
    }
    if matches!(
        state,
        "voice-plus-menu" | "voice-poll-create" | "voice-poll-voters" | "viewer-paging"
    ) {
        let chat = screen.read(cx).chat().clone();
        if state == "viewer-paging" {
            let shots = [
                solid(1600, 900, [0x8a, 0x4a, 0x2a, 0xff]),
                solid(900, 1200, [0x2a, 0x6a, 0x3a, 0xff]),
            ];
            chat.update(cx, |c, _| {
                for (i, shot) in shots.into_iter().enumerate() {
                    if let Some(shot) = shot {
                        c.fixture_picture(53, i, shot);
                    }
                }
            });
        }
        chat.update(cx, |c, cx| c.arrange_for_test(state, window, cx));
    }
    if state == "voice-thread-found" {
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.light_for_test(cx));
    }
    if state == "voice-jump" {
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.scroll_to_for_test(20, 0., cx));
    }
    if matches!(state, "voice-image-sending" | "voice-image-failed") {
        // Ben's picture, read from his computer, going up or refused.
        let stage = if state == "voice-image-sending" {
            crate::outbox::Stage::Uploading(42)
        } else {
            crate::outbox::Stage::Failed(Some("Too many requests, try again in 12 s.".into()))
        };
        let picture = gradient(1200, 800).map(|i| (std::path::PathBuf::from("lineup.png"), i));
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| {
            c.fixture_pending(
                "lineup for tonight, **check the bracket**",
                picture,
                stage,
                cx,
            )
        });
    }
    if state == "voice-link-preview" {
        // The cards' pictures, as their thumbnails arrive.
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, _| {
            if let Some(wide) = gradient(480, 252) {
                c.fixture_picture(LINK_WIDE, invid_core::text::PREVIEW, wide);
            }
            if let Some(square) = solid(160, 160, [0x3a, 0x7a, 0x2a, 0xff]) {
                c.fixture_picture(LINK_SMALL, invid_core::text::PREVIEW, square);
            }
        });
    }
    if state == "voice-command-again" {
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.fixture_unsure(cx));
    }
    if state.starts_with("voice-slash") {
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.fixture_slash(state, window, cx));
    }
    if state.starts_with("voice-webhook") {
        use invid_core::text::embed::picture_index;
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| {
            let pictures = match state {
                "voice-webhook-embed" => vec![
                    solid(64, 64, [0x40, 0x30, 0x24, 0xff]),
                    solid(64, 64, [0x14, 0x0c, 0x8b, 0xff]),
                ],
                "voice-webhook-fields" => vec![
                    solid(160, 160, [0x1a, 0x6a, 0xe8, 0xff]),
                    gradient(800, 300),
                ],
                "voice-webhook-pictures" | "voice-webhook-viewer" => vec![
                    delivered(200, 200, |x, _| [0xf4, (x / 2) as u8 + 60, 0x20, 0xff]),
                    // A line over a grid, as a graph.
                    delivered(1200, 480, |x, y| {
                        let line =
                            300 - ((f64::from(x) / 70.).sin() * 90.) as i64 - i64::from(x / 12);
                        match (i64::from(y) - line).abs() {
                            0..=4 => [0x73, 0xbf, 0x69, 0xff],
                            _ if x % 120 == 0 || y % 80 == 0 => [0x33, 0x36, 0x3d, 0xff],
                            _ => [0x18, 0x1b, 0x1f, 0xff],
                        }
                    }),
                    delivered(48, 48, |_, _| [0xe0, 0x2f, 0x44, 0xff]),
                    delivered(300, 200, |x, y| {
                        [0x32, (x / 3) as u8, (y / 2) as u8 + 90, 0xff]
                    }),
                    delivered(48, 48, |_, _| [0x57, 0x94, 0xf2, 0xff]),
                ],
                _ => Vec::new(),
            };
            for (n, picture) in pictures.into_iter().enumerate() {
                if let Some(picture) = picture {
                    c.fixture_picture(HOOKED, picture_index(n), picture);
                }
            }
            match state {
                "voice-webhook-link" => {
                    // Long enough to take several lines, without a space.
                    let url = format!(
                        "https://ci.example.com/runs/412?token={}",
                        "a1b2c3".repeat(40)
                    );
                    c.ask_link_for_test(&url, cx)
                }
                "voice-webhook-pins" => c.panel = Some(Panel::Pins),
                "voice-webhook-viewer" => c.view_picture_for_test(HOOKED, picture_index(1)),
                _ => {}
            }
            cx.notify();
        });
    }
    if state.starts_with("voice-play-") {
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, _| {
            if let Some(wide) = gradient(480, 270) {
                c.fixture_picture(PLAY_CARD, invid_core::text::PREVIEW, wide);
            }
        });
        let all = invid_watch::Can {
            play: true,
            seek: true,
            time: true,
            volume: true,
            mute: true,
        };
        let can = match state {
            "voice-play-live" => invid_watch::Can {
                seek: false,
                time: false,
                ..all
            },
            "voice-play-spotify" => invid_watch::Can {
                volume: false,
                ..all
            },
            _ => all,
        };
        if state != "voice-play-links" {
            chat.update(cx, |c, cx| {
                c.play_for_test(PLAY_CARD, cx);
                let error = (state == "voice-play-error").then_some("unreachable");
                (c.personal).update(cx, |p, cx| p.heard_for_preview(can, error, cx));
                match state {
                    // Its message is item 31.
                    "voice-play-half" => c.scroll_to_for_test(31, 190., cx),
                    "voice-play-away" => c.scroll_to_for_test(50, 0., cx),
                    _ => {}
                }
            });
        }
    }
    if state == "voice-link-preview-composer" {
        // A link typed: its card above the box, ready to go with it.
        let chat = screen.read(cx).chat().clone();
        let card = invid_core::link_preview::Card {
            url: "https://store.example.com/news/patch-12".into(),
            title: "Patch 12: new maps, ranked changes and a fix for the long-standing audio bug".into(),
            description: Some(
                "Two new maps join the pool, ranked placements are shorter, and voice chat no longer cuts out after a round restart.".into(),
            ),
            site: Some("Example Games".into()),
            image: Some(invid_core::link_preview::Thumbnail {
                jpeg: Arc::new(Vec::new()),
                width: 480,
                height: 252,
            }),
        };
        chat.update(cx, |c, cx| {
            c.fixture_composer_card(
                "patch notes are up https://store.example.com/news/patch-12",
                card,
                gradient(480, 252),
                window,
                cx,
            )
        });
    }
    if state == "voice-chat-formatting" {
        // One spoiler shown, the other still hidden.
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.reveal_for_test(SPOILERS, 1, cx));
    }
    if state == "voice-emoji-suggestions" {
        // `:pa` typed: the server's party, then standard emoji, as a list
        // the width of the message box.
        let pictures = screen.read(cx).session.read(cx).pictures.clone();
        pictures.update(cx, |p, _| {
            p.insert(here("emoji:e1"), solid(32, 32, [0x2b, 0xb3, 0xf4, 0xff]));
        });
        let chat = screen.read(cx).chat().clone();
        chat.update(cx, |c, cx| c.type_for_test(":pa", cx));
    }
    if matches!(state, "polish-category-image" | "polish-category-edit") {
        // Iconic's own picture: a dark red square.
        let pictures = screen.read(cx).session.read(cx).pictures.clone();
        pictures.update(cx, |p, _| {
            p.insert(
                here(&format!("category:{ICONIC_PICTURE}")),
                solid(32, 32, [0x14, 0x0c, 0x8b, 0xff]),
            )
        });
    }
    screen.update(cx, |s, cx| match state {
        "voice-member-menu" => s.member_menu(BEN, false, point(px(160.), px(324.)), window, cx),
        "voice-channel-menu" => {
            let items = super::menus::channel_items(s, "gaming", cx);
            crate::ui::context_menu::open(point(px(120.), px(236.)), items, window, cx);
        }
        "voice-kicked" => toast::show(Toast::info("You were moved", "ana moved you to Lobby."), cx),
        "voice-files" => {
            s.open_ask(Ask::Files("lobby".into()), window, cx);
            toast::show(Toast::done("Downloaded tuesday demo.txt", ""), cx);
        }
        "voice-client-info-self" => s.open_ask(Ask::Info(ANA), window, cx),
        "voice-client-info-long" => s.open_ask(Ask::Info(BEN), window, cx),
        "voice-client-info" => {
            s.open_ask(Ask::Info(BEN), window, cx);
            toast::show(Toast::done("Downloaded tuesday demo.txt", ""), cx);
        }
        "voice-audio-mode" => {
            s.open_ask(Ask::NewChannel(NewKind::Voice, None), window, cx);
        }
        "voice-create-category" => {
            s.open_ask(Ask::NewChannel(NewKind::Category, None), window, cx);
            if let Some(form) = s.channel_form.as_mut() {
                form.icon = "emoji_events";
                form.name.update(cx, |f, cx| f.set_value("Raids", cx));
            }
            // The reference's name field had lost the focus by then.
            window.on_next_frame(|window, cx| {
                window.on_next_frame(|window, cx| window.blur(cx));
                cx.refresh_windows();
            });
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
        // Every kind shown, the server's own lines and how people went.
        "voice-log-server" => s.chat().update(cx, |c, cx| {
            c.log_prefs.hidden.clear();
            c.open_panel(Panel::Log, cx);
        }),
        "voice-log-kept" | "voice-log-kept-menu" | "voice-log-kept-clear" => {
            s.chat().update(cx, |c, cx| {
                c.log_prefs.hidden.clear();
                c.open_panel(Panel::Log, cx);
                c.fixture_kept_log(super::fixtures::kept_log(), cx);
                c.log_menu = state == "voice-log-kept-menu";
                if state == "voice-log-kept-clear" {
                    c.ask_to_clear_kept_log(cx);
                }
            })
        }
        #[cfg(feature = "preview")]
        "voice-spelling" | "voice-spelling-menu" => {
            crate::spelling::load_now(cx);
            let text = "@ana has anyone recieved the update? See https://exmple.test/a :thumbsup:";
            s.chat().update(cx, |c, cx| c.fixture_draft(text, cx));
            if state == "voice-spelling-menu" {
                press_soon(point(px(518.), px(862.)), gpui::MouseButton::Right, window);
            }
        }
        #[cfg(feature = "preview")]
        "mention-composer" => {
            let text = "thanks <@5>, <@&raid> start at 8 and **<@6> leads**. \
                        @here say so if you can't, @eve as typed";
            s.chat().update(cx, |c, cx| {
                c.fixture_draft(text, cx);
                c.focus_composer(window, cx);
            });
        }
        #[cfg(feature = "preview")]
        "mention-card" => press_soon(point(px(560.), px(313.)), gpui::MouseButton::Left, window),
        #[cfg(feature = "preview")]
        "voice-composer-formatting" | "voice-composer-formatting-off" => {
            crate::formatting::set(state == "voice-composer-formatting", cx);
            let text = "**bold** *italic* __underline__ ~~struck~~ ***both*** ||spoiler|| \
                        `inline code` \\*as typed\\*\n\
                        > a quote with **bold** in it\n\
                        ```rust\n\
                        // Hit points left.\n\
                        let hp: u32 = 42;\n\
                        ```\n\
                        and **not closed";
            s.chat().update(cx, |c, cx| {
                c.fixture_draft(text, cx);
                c.focus_composer(window, cx);
            });
        }
        "voice-log" => s.chat().update(cx, |c, cx| {
            use invid_core::moderation::LogKind;
            c.open_panel(Panel::Log, cx);
            c.log_prefs.hidden = vec![LogKind::People, LogKind::Status];
            c.log_menu = true;
        }),
        "voice-files-uploading"
        | "voice-files-finishing"
        | "voice-files-queued"
        | "voice-files-failed" => {
            s.open_ask(Ask::Files("files-room".into()), window, cx);
            let upload = |key, name: &str, size, done, started, finished| super::files::Upload {
                key,
                channel: "files-room".into(),
                path: std::path::PathBuf::from(name),
                name: name.into(),
                size,
                done,
                failure: None,
                started,
                finished,
            };
            match state {
                "voice-files-uploading" => {
                    s.uploads = vec![upload(1, "notes.txt", 1_300, 0.42, true, false)];
                }
                "voice-files-finishing" => {
                    s.uploads = vec![upload(1, "notes.txt", 1_300, 1., true, false)];
                }
                "voice-files-queued" => {
                    s.uploads = vec![
                        upload(1, "notes.txt", 1_300, 1., true, true),
                        upload(2, "replay.mp4", 5_242_880, 0.63, true, false),
                        upload(3, "screenshot.png", 482_000, 0., false, false),
                    ];
                }
                _ => {
                    let limit = FileLimit {
                        max_bytes: Some(1_048_576.),
                        enabled: true,
                    };
                    let mut big = upload(1, "replay.bin", 2_097_152, 0., false, false);
                    big.failure = super::files::refusal(2_097_152, &limit);
                    let mut empty = upload(2, "blank.txt", 0, 0., false, false);
                    empty.failure = super::files::refusal(0, &limit);
                    s.uploads = vec![big, empty];
                    toast::show(
                        Toast::done("Uploaded notes.txt", "It's in this channel's files."),
                        cx,
                    );
                }
            }
        }
        // Drags held still: the row being moved dimmed, where it would land,
        // and for a person the name GPUI draws under the pointer.
        "voice-channel-drag" | "polish-drag-line-up" => {
            let (moving, target, edge) = if state == "voice-channel-drag" {
                ("order-a", "order-b", super::model::Edge::After)
            } else {
                ("order-c", "order-a", super::model::Edge::Before)
            };
            s.drag.channel = Some(moving.into());
            s.drag.slot = Some((target.into(), edge));
            s.drag.still = Some(None);
        }
        "voice-holding-member" => {
            s.drag.member = Some(BEN);
            s.drag.over = Some("raid-night".into());
            s.drag.still = Some(Some(("ben".into(), point(px(62.), px(354.)))));
        }
        "server-menu" | "server-menu-connected" => {
            let address = if state == "server-menu" {
                super::fixtures::HOME
            } else {
                super::fixtures::COMMS
            };
            let items = super::menus::server_items(s, &cx.entity(), address, cx);
            let key = format!("rail-server-{address}").into();
            let side = crate::ui::context_menu::Side::Beside;
            crate::ui::context_menu::open_beside_button(key, side, items, false, window, cx);
        }
        "server-icon" | "server-icon-empty" | "server-icon-chosen" | "server-icon-error" => {
            s.open_server_settings(super::fixtures::COMMS, None, window, cx);
            let Some(editor) = (s.server_settings.as_ref())
                .and_then(|page| page.overview.as_ref())
                .map(|overview| overview.read(cx).icon.clone())
            else {
                return;
            };
            use invid_core::server_icon::{MAX_BYTES, Picked};
            let file = match state {
                // Wide, so its middle shows.
                "server-icon-chosen" => super::fixtures::server_icon_file(1, 400, 240),
                "server-icon-error" => {
                    let mut large = super::fixtures::server_icon_file(1, 64, 64);
                    large.resize(MAX_BYTES + 1, 0);
                    large
                }
                _ => return,
            };
            editor.update(cx, |e, cx| {
                e.chosen("team-badge.png".into(), Picked::new(file), cx)
            });
        }
        "server-settings-changed" => {
            s.open_server_settings(super::fixtures::COMMS, None, window, cx);
            let page = s.server_settings.as_ref();
            if let Some(overview) = page.and_then(|page| page.overview.clone()) {
                overview.update(cx, |o, cx| {
                    let long = "A name much longer than the sixty characters a server's can have";
                    o.name.update(cx, |f, cx| f.set_value(long, cx));
                    o.colour.update(cx, |f, cx| f.set(None, cx));
                });
            }
        }
        "server-settings"
        | "server-settings-old"
        | "server-settings-roles"
        | "server-settings-invites"
        | "server-settings-bans"
        | "server-settings-key"
        | "server-settings-moderator" => {
            use super::server_settings::Section;
            let section = match state {
                "server-settings-roles" => Some(Section::Roles),
                "server-settings-invites" => Some(Section::Invites),
                "server-settings-bans" => Some(Section::Bans),
                "server-settings-key" => Some(Section::Key),
                _ => None,
            };
            s.open_server_settings(super::fixtures::COMMS, section, window, cx);
        }
        "server-settings-webhooks-menu" => {
            let items = super::menus::channel_items(s, "alerts", cx);
            crate::ui::context_menu::open(point(px(120.), px(200.)), items, window, cx);
        }
        "server-settings-webhooks-unset" => {
            // From Server settings: no channel is picked yet.
            let section = Some(super::server_settings::Section::Integrations);
            s.open_server_settings(super::fixtures::COMMS, section, window, cx);
        }
        "voice-bots" => s.chat().clone().update(cx, |c, cx| {
            c.panel = Some(Panel::Users);
            cx.notify();
        }),
        "voice-bot-menu" => s.member_menu(DICE, false, point(px(700.), px(300.)), window, cx),
        "voice-bot-card" => {
            let card = s.chat().clone().update(cx, |c, cx| c.mentioned(DICE, cx));
            if let Some(items) = card.and_then(|c| c.bot_items()) {
                crate::ui::context_menu::open_card(point(px(420.), px(300.)), items, window, cx);
            }
        }
        // As the notice opens them, under the webhooks.
        "server-settings-webhooks-bots" => s.open_bots(window, cx),
        name if name.starts_with("server-settings-bots") => {
            let section = Some(super::server_settings::Section::Integrations);
            s.open_server_settings(super::fixtures::COMMS, section, window, cx);
            let Some(editor) = s.server_settings.as_ref().and_then(|p| p.bots.clone()) else {
                return;
            };
            let bot = (s.session.read(cx).connected_view())
                .and_then(|v| v.community.bots.as_ref()?.first().cloned());
            let Some(bot) = bot else {
                return;
            };
            editor.update(cx, |e, cx| match state {
                "server-settings-bots-renew" => {
                    let asking = super::bots::Asking::NewToken {
                        id: bot.id,
                        name: bot.name.clone(),
                        remove_devices: true,
                    };
                    e.put(asking, cx)
                }
                "server-settings-bots-rename" => e.start_edit(&bot, cx),
                "server-settings-bots-token" | "server-settings-bots-token-shown" => {
                    let text = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_AbCdE";
                    if let Some(token) = invid_core::bot::Token::new(text) {
                        e.show_made(invid_core::bot::Made { bot, token }, cx);
                        e.reveal(state.ends_with("-shown"), cx);
                    }
                }
                _ => {}
            });
        }
        name if name.starts_with("server-settings-webhooks") => {
            // The voice channel this person is in isn't theirs to write in.
            let lobby = (s.session.read(cx).connected_view())
                .and_then(|v| v.voice.channel.clone())
                .filter(|_| state == "server-settings-webhooks-blocked");
            let channel = lobby.unwrap_or_else(|| "alerts".into());
            s.open_webhooks(channel, window, cx);
            let Some(editor) = s.server_settings.as_ref().and_then(|p| p.webhooks.clone()) else {
                return;
            };
            let list = (s.session.read(cx).connected_view())
                .and_then(|v| v.community.webhooks.clone())
                .unwrap_or_default();
            editor.update(cx, |e, cx| {
                if state != "server-settings-webhooks-channel" {
                    e.show_all(cx);
                }
                let Some(webhook) = list.get(1) else {
                    return;
                };
                if state == "server-settings-webhooks-edit" {
                    e.start_edit(webhook, cx);
                } else if state.contains("-made") {
                    let token = "Vq3xJ0aWm-7tYbLr_2KdNgVq3xJ0aWm-7tYbLr_2Kd9";
                    if let Some(made) = invid_core::webhook::Made::new(webhook.clone(), token) {
                        e.show_made(made, cx);
                    }
                }
            });
            if state == "server-settings-webhooks-regenerate"
                && let Some(w) = list.first()
            {
                let event = super::webhooks::WebhookEvent::Regenerate(w.id, w.name.clone());
                s.webhook_event(&event, cx);
            }
        }
        "invite-new" | "invite-list" => s.open_ask(Ask::Invite(None), window, cx),
        "invite-made" | "invite-made-local" | "invite-made-direct" => {
            s.open_ask(Ask::Invite(Some("lobby".into())), window, cx);
            if let (Some(editor), Some(invite)) =
                (s.invite.clone(), invites_made().into_iter().next())
            {
                editor.update(cx, |e, cx| {
                    e.show_made(invite, cx);
                    if state == "invite-made-direct" {
                        e.fixture_direct(cx);
                    }
                });
            }
        }
        "invite-revoke" => {
            s.open_ask(Ask::Invite(None), window, cx);
            s.ask_revoke("your invite", "token".into(), cx);
        }
        "invite-channel-menu" => {
            let items = super::menus::channel_items(s, "lobby", cx);
            crate::ui::context_menu::open(point(px(120.), px(200.)), items, window, cx);
        }
        "voice-search"
        | "voice-search-results"
        | "voice-search-matches"
        | "voice-pins-captions"
        | "voice-threads"
        | "voice-threads-open"
        | "voice-thread-found"
        | "voice-threads-archived"
        | "voice-threads-archived-empty" => s.chat().update(cx, |c, cx| {
            c.panel = Some(if state == "voice-pins-captions" {
                super::screen::Panel::Pins
            } else if state.starts_with("voice-threads") {
                super::screen::Panel::Threads
            } else {
                super::screen::Panel::Search
            });
            cx.notify();
        }),
        "voice-search-menu" | "voice-search-from" | "voice-search-name" => {
            let typed = match state {
                "voice-search-from" => "loot from:",
                "voice-search-name" => "be",
                _ => "",
            };
            s.chat().update(cx, |c, cx| {
                c.open_panel(Panel::Users, cx);
                c.search_for_test(typed, window, cx);
            });
        }
        "voice-header-menu" => s.chat().update(cx, |c, cx| {
            c.open_panel(Panel::Users, cx);
            c.menu_for_test(cx);
        }),
        "nickname-dialog" => s.open_ask(Ask::Nickname(EVE), window, cx),
        "nickname-dialog-long" => {
            s.open_ask(Ask::Nickname(ANA), window, cx);
            let long = "The one and only Wren of the north";
            s.fields.ask.update(cx, |f, cx| f.set_value(long, cx));
        }
        "nickname-card" => {
            let session = s.session.clone();
            if let Some(view) = session.read(cx).connected_view().cloned() {
                let person = super::status::person(&session, &view, EVE, "eve", cx);
                let click = click_at(160., 364.);
                crate::ui::profile_card::show("preview", person, &click, window, cx);
            }
        }
        "nickname-client-info" => s.open_ask(Ask::Info(EVE), window, cx),
        "nickname-member-menu" => s.member_menu(ANA, false, point(px(160.), px(324.)), window, cx),
        "status-menu" => s.bar().update(cx, |b, cx| b.open_menu(cx)),
        "status-editor" | "status-editor-new" => s.open_ask(Ask::Status, window, cx),
        "status-emoji" => {
            s.open_ask(Ask::Status, window, cx);
            if let Some(editor) = s.status.clone() {
                editor.update(cx, |e, cx| {
                    let click = click_at(520., 420.);
                    e.pick(&click, window, cx)
                });
            }
        }
        "voice-bar-menu" | "record-menu" => s.bar().update(cx, |b, cx| b.open_menu(cx)),
        "record-own" => {
            s.session.update(cx, |s, _| {
                let since = (s.connected_view()).and_then(|v| v.voice.recording.since);
                s.frozen = since.map(|at| at + std::time::Duration::from_secs(754));
            });
            s.chat().update(cx, |c, cx| c.open_panel(Panel::Log, cx));
        }
        "record-other" | "priority-speaker" => {
            s.chat().update(cx, |c, cx| c.open_panel(Panel::Users, cx));
        }
        "whisper-own" | "whisper-other" | "whisper-both" => {
            s.session.update(cx, |s, _| {
                s.hotkeys.whispers_for_preview(&WHISPER_LISTS);
            });
            s.chat().update(cx, |c, cx| c.open_panel(Panel::Users, cx));
        }
        "whisper-refused" => {
            let why = "Nobody on “Raid leads” can be whispered to now.";
            crate::ui::toast::show(crate::ui::Toast::danger("Not whispering", why), cx);
        }
        "record-refused" => s.session.update(cx, |s, cx| {
            let why = "Can't record: cara has an older version of Invid, which can't show that you are recording.";
            s.tell_recording_for_preview(invid_core::recording::Told::Failed(why.into()), cx);
        }),
        "record-saved" => s.session.update(cx, |s, cx| {
            let told = invid_core::recording::Told::Saved {
                path: "/home/ben/Music/Invid Recordings/Friday Night Squad - Lobby - 2026-12-24 07.55.12.ogg".into(),
                seconds: 754.,
                why: invid_core::recording::Why::Notice,
            };
            s.tell_recording_for_preview(told, cx);
        }),
        "voice-share-picker" => {
            // Patch notes picked, at 1080p and 30 fps.
            let thumbnails = s
                .session()
                .read(cx)
                .connected_view()
                .and_then(|v| v.voice.share.sources.clone())
                .map(|list| list.thumbnails)
                .unwrap_or_default();
            let colour = |id: &str| match id {
                "raid" => [0x2a, 0x8a, 0xdc, 0xff],
                _ => [0xd6, 0x2a, 0xd6, 0xff],
            };
            let pictures: Vec<_> = thumbnails
                .into_iter()
                .filter_map(|(id, bytes)| Some((id.clone(), bytes, solid(320, 180, colour(&id))?)))
                .collect();
            s.bar().update(cx, |b, cx| {
                b.open_share(window, cx);
                if let Some(panel) = b.share_panel() {
                    panel.update(cx, |p, _| {
                        p.choose(1080, 30, false);
                        p.preview_pick("notes", pictures);
                    });
                }
            })
        }
        "voice-share-popover" | "voice-sharing" => {
            // The spec had shared at 720p, 15 fps, without sound before.
            if state == "voice-sharing"
                && let Some(frame) = screen_frame()
            {
                s.chat().update(cx, |c, cx| {
                    c.panes
                        .read(cx)
                        .stage
                        .clone()
                        .update(cx, |st, _| st.put(BEN, frame))
                });
            }
            s.bar().update(cx, |b, cx| {
                b.open_share(window, cx);
                if let Some(panel) = b.share_panel() {
                    panel.update(cx, |p, _| p.choose(720, 15, false));
                }
            })
        }
        "voice-share" | "voice-share-from-picker" => {
            let who = if state == "voice-share" { BEN } else { ANA };
            if let Some(frame) = screen_frame() {
                s.chat().update(cx, |c, cx| {
                    c.panes.read(cx).stage.clone().update(cx, |st, cx| {
                        st.put(who, frame);
                        cx.notify();
                    })
                });
            }
        }
        "voice-share-ended" => toast::show(
            Toast::info(
                "Screen share ended",
                "The screen or window is no longer available.",
            ),
            cx,
        ),
        "voice-old-server" => s.open_ask(Ask::Channel("lobby".into()), window, cx),
        "voice-roles-no-colour" => {
            let address = s.session.read(cx).viewed_address();
            let section = Some(super::server_settings::Section::Roles);
            s.open_server_settings(&address, section, window, cx);
            let community = s.session.read(cx).connected_view().map(|v| v.community.clone());
            if let (Some(r), Some(c)) = (s.roles.as_mut(), community) {
                r.show_for_test("regular", &c, cx);
            }
        }
        "voice-roles" => {
            let address = s.session.read(cx).viewed_address();
            let section = Some(super::server_settings::Section::Roles);
            s.open_server_settings(&address, section, window, cx);
            // 70-voice-roles was taken with the fields scrolled 35px.
            if let Some(r) = s.roles.as_ref() {
                r.scroll
                    .set_offset(point(px(0.), -theme::scaled(35., window)));
            }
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

/// Scrolls the chat, the sidebar and the member list a step each frame for
/// 240 frames, then prints how long the frames took and quits.
fn stress_scroll(screen: Entity<VoiceScreen>, window: &mut Window) {
    struct Run {
        frame: usize,
        last: std::time::Instant,
        took: Vec<f64>,
    }
    fn step(screen: Entity<VoiceScreen>, run: Rc<RefCell<Run>>, window: &mut Window, cx: &mut App) {
        let now = std::time::Instant::now();
        {
            let mut r = run.borrow_mut();
            if r.frame > 10 {
                let took = now.duration_since(r.last).as_secs_f64() * 1000.;
                r.took.push(took);
            }
            r.last = now;
            r.frame += 1;
        }
        let frame = run.borrow().frame;
        if frame > 250 {
            let mut took = run.borrow().took.clone();
            took.sort_by(f64::total_cmp);
            let at = |q: f64| took[((took.len() - 1) as f64 * q) as usize];
            eprintln!(
                "stress scroll: {} frames, median {:.1} ms, 95th {:.1} ms, worst {:.1} ms",
                took.len(),
                at(0.5),
                at(0.95),
                at(1.)
            );
            cx.quit();
            return;
        }
        // Down for the first half, back up for the second.
        let delta = if frame < 130 { -60. } else { 60. };
        screen.update(cx, |s, cx| {
            let offset = s.channels_scroll.offset();
            let max = s.channels_scroll.max_offset().y;
            let y = (offset.y + px(delta / 4.)).clamp(-max, px(0.));
            s.channels_scroll.set_offset(point(offset.x, y));
            s.chat()
                .update(cx, |c, cx| c.scroll_for_test(px(delta), cx));
            cx.notify();
        });
        window.on_next_frame(move |window, cx| step(screen, run, window, cx));
    }
    let run = Rc::new(RefCell::new(Run {
        frame: 0,
        last: std::time::Instant::now(),
        took: Vec::new(),
    }));
    window.on_next_frame(move |window, cx| step(screen, run, window, cx));
}

/// A picture of one colour (BGRA), for fixtures.
/// A picture with a gradient, as a photo might be.
pub(super) fn gradient(width: u32, height: u32) -> Option<Arc<gpui::RenderImage>> {
    let picture = image::RgbaImage::from_fn(width, height, |x, y| {
        // BGRA, as the window draws it.
        image::Rgba([
            90,
            (30 + y * 120 / height) as u8,
            (40 + x * 180 / width) as u8,
            255,
        ])
    });
    Some(Arc::new(gpui::RenderImage::new([image::Frame::new(
        picture,
    )])))
}

fn solid(width: u32, height: u32, bgra: [u8; 4]) -> Option<Arc<gpui::RenderImage>> {
    let bytes = bgra
        .iter()
        .copied()
        .cycle()
        .take((width * height * 4) as usize)
        .collect();
    crate::video_frame(width, height, bytes)
}

/// A shared screen as the references' test capture sent it: 16:9, dark grey.
fn screen_frame() -> Option<Arc<gpui::RenderImage>> {
    solid(1280, 720, [0x28, 0x28, 0x28, 0xff])
}
