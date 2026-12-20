//! Messages mode from fixture data: the people, conversations and messages
//! of the 1.0.0 reference images (lockjaw, sn0wman, mira, praxis; the group
//! "ANZ Open — Div 1"), with no website behind them.
use gpui::{AnyView, App, AppContext, Entity, Window};
use invid_core::{
    account::User,
    inbox::{
        Conversation, DEFAULT_REACTIONS, Kind, Message, Notification, People, Person, Presence,
        Reaction, Reply, Request, Thread,
    },
};
use invid_shell::{
    screens::messages::{model::Messenger, notifications::Notifications, screen::MessagesScreen},
    state::AppState,
};
use std::time::{SystemTime, UNIX_EPOCH};

pub const GROUP: &str = "c-anz";
pub const MIRA: &str = "c-mira";
pub const PRAXIS: &str = "c-praxis";
const RED: &str = "fixture/red.png";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Today at `h:m`, local time (the capture runs with TZ=UTC).
fn today(h: i64, m: i64) -> i64 {
    let n = now();
    n - n.rem_euclid(86_400) + h * 3600 + m * 60
}

pub fn person(id: u64, name: &str, presence: Option<Presence>) -> Person {
    Person {
        id,
        username: name.into(),
        avatar: (id == 2).then(|| RED.into()),
        presence,
        last_seen: matches!(presence, Some(Presence::Offline)).then(|| "2 hours ago".into()),
        is_me: id == 1,
        owner: id == 2,
    }
}

pub fn me() -> Person {
    person(1, "NuKleZ", Some(Presence::Online))
}
pub fn lockjaw() -> Person {
    person(2, "lockjaw", Some(Presence::Online))
}
pub fn snowman() -> Person {
    person(3, "sn0wman", Some(Presence::Idle))
}
pub fn mira() -> Person {
    person(4, "mira", Some(Presence::Offline))
}
pub fn praxis() -> Person {
    person(5, "praxis", Some(Presence::Offline))
}

pub fn rows(active: Option<&str>) -> Vec<Conversation> {
    let group = Conversation {
        id: GROUP.into(),
        name: "ANZ Open — Div 1".into(),
        kind: Kind::Group,
        last_message: Some("Server is live, join when ready.".into()),
        last_message_at: Some(now() - 5 * 60),
        last_message_id: Some(16),
        last_system: false,
        last_sender_id: Some(2),
        last_sender: Some("lockjaw".into()),
        unread: if active == Some(GROUP) { 0 } else { 3 },
        presence: None,
        pinned: false,
        muted: false,
        archived: false,
        mention: active != Some(GROUP),
        participants: vec![me(), lockjaw(), snowman()],
        primary: None,
    };
    let mira_row = Conversation {
        id: MIRA.into(),
        name: "mira".into(),
        kind: Kind::Direct,
        last_message: Some("GG! Rematch next week?".into()),
        last_message_at: Some(now() - 3 * 3600),
        last_message_id: Some(20),
        last_system: false,
        last_sender_id: Some(4),
        last_sender: Some("mira".into()),
        unread: 0,
        presence: Some(Presence::Offline),
        pinned: false,
        muted: true,
        archived: false,
        mention: false,
        participants: vec![me(), mira()],
        primary: Some(mira()),
    };
    vec![group, mira_row]
}

pub fn people() -> People {
    People {
        // 1.0.0's friends list had lockjaw without his picture.
        friends: vec![
            Person {
                avatar: None,
                ..lockjaw()
            },
            snowman(),
            mira(),
        ],
        requests: vec![Request {
            person: person(6, "dez", Some(Presence::Offline)),
            sent: "2 days ago".into(),
            notification_id: Some(40),
        }],
    }
}

pub fn message(id: u64, from: &Person, at: i64, text: &str) -> Message {
    Message {
        id,
        text: text.into(),
        deleted: false,
        edited_at: None,
        media: Vec::new(),
        sender_id: Some(from.id),
        sender: Some(from.username.clone()),
        sender_avatar: None,
        created_at: at,
        system: false,
        client_msg_id: None,
        reactions: Vec::new(),
        reply_to: None,
        pending_attachments: 0,
    }
}

/// The group of 02-thread.png.
pub fn group_thread() -> Thread {
    let mut created = message(10, &lockjaw(), today(7, 0), "lockjaw created the group");
    created.system = true;
    let mut mine = message(12, &me(), today(7, 3), "<img src=x onerror=alert(1)>");
    mine.reactions = vec![Reaction {
        emoji: "\u{1f525}".into(),
        count: 1,
        users: vec![2],
    }];
    let mut reply = message(
        16,
        &lockjaw(),
        today(7, 36),
        "Server is live, join when ready.",
    );
    reply.reply_to = Some(Reply {
        id: 14,
        sender: Some("sn0wman".into()),
        preview: "@NuKleZ who's free for the semi?".into(),
        deleted: false,
    });
    Thread {
        id: GROUP.into(),
        name: "ANZ Open — Div 1".into(),
        kind: Kind::Group,
        participants: vec![me(), lockjaw(), snowman()],
        messages: vec![
            created,
            message(
                11,
                &lockjaw(),
                today(7, 1),
                "Bracket is up, we're on Nuke first.",
            ),
            mine,
            message(
                14,
                &snowman(),
                today(7, 35),
                "@NuKleZ who's free for the semi?",
            ),
            reply,
        ],
        has_more: false,
        read_cursors: vec![(1, Some(12)), (2, Some(16)), (3, Some(14))],
        archived: false,
        pinned: false,
        muted: false,
        owner: false,
        blocked_either: false,
        blocked_by_me: false,
        account_deleted: false,
        previous_read: Some(12),
        reactions: DEFAULT_REACTIONS.map(str::to_owned).to_vec(),
    }
}

/// A sunset-like gradient as a PNG photo, as 1.0.0's fixture had.
pub fn photo() -> (invid_core::inbox::Photo, std::sync::Arc<gpui::RenderImage>) {
    // 800x500 with a diagonal gradient and a sun, sampled from the
    // reference lightbox (extra-photo-lightbox.png shows it at full size).
    let image = image::RgbaImage::from_fn(800, 500, |x, y| {
        let t = (x as f32 / 799. + y as f32 / 499.) / 2.;
        let (dx, dy) = (x as f32 - 560., y as f32 - 170.);
        if dx * dx + dy * dy < 60. * 60. {
            return image::Rgba([0xff, 0xd2, 0x7a, 0xff]);
        }
        let r = (61. + 160. * t).round() as u8;
        let g = (43. + 99. * t).round() as u8;
        let b = (105. - 47. * t).round() as u8;
        image::Rgba([r, g, b, 0xff])
    });
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("PNG");
    let photo = invid_core::inbox::Photo::from_bytes(png).expect("photo");
    let shown = invid_shell::screens::messages::photo::decode(
        &photo,
        invid_shell::screens::messages::photo::INLINE_SIDE,
        true,
    )
    .expect("decoded");
    (photo, shown)
}

/// The group with lockjaw's photo after the reply (extra-confirm-dialog.png).
pub fn group_thread_with_photo() -> (Thread, invid_core::inbox::Media) {
    let mut thread = group_thread();
    let media = invid_core::inbox::Media {
        path: Some("/mobile/messages/media/fixture.png".into()),
        attachment_id: Some(1),
        kind: invid_core::inbox::MediaKind::Image,
        url: None,
        duration_ms: None,
        waveform: Vec::new(),
    };
    let mut look = message(18, &lockjaw(), today(7, 37), "Look at this");
    look.media = vec![media.clone()];
    thread.messages.push(look);
    // A voice note with its bars, and one without (the website's
    // placeholder shape).
    for (id, waveform, seconds) in [
        (
            19,
            (0..64).map(|i| ((i * 37) % 100) as u8).collect(),
            14_200,
        ),
        (20, Vec::new(), 3_000),
    ] {
        let mut note = message(id, &lockjaw(), today(7, 38), "");
        note.media = vec![invid_core::inbox::Media {
            path: None,
            attachment_id: Some(id),
            kind: invid_core::inbox::MediaKind::Audio,
            url: None,
            duration_ms: Some(seconds),
            waveform,
        }];
        thread.messages.push(note);
    }
    (thread, media)
}

/// An empty conversation with one person (05-notifications.png).
pub fn direct_thread(id: &str, with: Person) -> Thread {
    Thread {
        id: id.into(),
        name: with.username.clone(),
        kind: Kind::Direct,
        participants: vec![me(), with],
        messages: Vec::new(),
        has_more: false,
        read_cursors: Vec::new(),
        archived: false,
        pinned: false,
        muted: false,
        owner: false,
        blocked_either: false,
        blocked_by_me: false,
        account_deleted: false,
        previous_read: None,
        reactions: DEFAULT_REACTIONS.map(str::to_owned).to_vec(),
    }
}

pub fn notifications() -> Vec<Notification> {
    vec![
        Notification {
            id: 1,
            unread: true,
            created_at: Some(now() - 12 * 60),
            icon: Some("emoji_events".into()),
            text: Some("Quarterfinal scheduled for Saturday 7 PM".into()),
            link: Some("/tournaments".into()),
        },
        Notification {
            id: 2,
            unread: false,
            created_at: Some(now() - 2 * 3600),
            icon: Some("forum".into()),
            text: Some("New reply in Map pool feedback".into()),
            link: Some("/forum".into()),
        },
    ]
}

/// A messenger over the fixture rows, with lockjaw's red picture.
pub fn messenger(
    state: &Entity<AppState>,
    rows: Vec<Conversation>,
    cx: &mut App,
) -> Entity<Messenger> {
    messenger_with(state, rows, people(), cx)
}

/// The rows after lockjaw's photo arrived ("lockjaw: Look at this").
pub fn rows_after_photo(active: Option<&str>) -> Vec<Conversation> {
    let mut rows = rows(active);
    rows[0].last_message = Some("Look at this".into());
    rows[0].last_message_id = Some(18);
    rows
}

pub fn messenger_with(
    state: &Entity<AppState>,
    rows: Vec<Conversation>,
    people: People,
    cx: &mut App,
) -> Entity<Messenger> {
    messenger_as("NuKleZ", state, rows, people, cx)
}

/// The messenger signed in as `username`.
pub fn messenger_as(
    username: &str,
    state: &Entity<AppState>,
    rows: Vec<Conversation>,
    people: People,
    cx: &mut App,
) -> Entity<Messenger> {
    let state = state.clone();
    let messenger = cx.new(|cx| {
        Messenger::fixture(
            User {
                id: 1,
                username: username.into(),
            },
            state,
            rows,
            people,
            cx,
        )
    });
    let red = invid_shell::video_frame(4, 4, [0x00, 0x00, 0xff, 0xff].repeat(16));
    if let Some(red) = red {
        let pictures = messenger.read(cx).pictures.clone();
        pictures.update(cx, |p, _| p.insert(RED, red));
    }
    messenger
}

/// The signed-in screen with `open` showing `thread`.
pub fn screen(
    state: &Entity<AppState>,
    open: Option<(&str, Thread, Option<u64>)>,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<MessagesScreen>, Entity<Messenger>) {
    let active = open.as_ref().map(|(id, ..)| *id);
    let messenger = messenger(state, rows(active), cx);
    screen_over(state, messenger, open, window, cx)
}

/// The signed-in screen over `messenger`, with `open` showing `thread`.
pub fn screen_over(
    state: &Entity<AppState>,
    messenger: Entity<Messenger>,
    open: Option<(&str, Thread, Option<u64>)>,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<MessagesScreen>, Entity<Messenger>) {
    let s = state.clone();
    let m = messenger.clone();
    let screen = cx.new(|cx| MessagesScreen::fixture(m, s, window, cx));
    if let Some((id, thread, unread_from)) = open {
        messenger.update(cx, |m, cx| m.open(id.to_owned(), cx));
        screen.update(cx, |s, cx| s.open(id.to_owned(), window, cx));
        if let Some(view) = screen.read(cx).thread().cloned() {
            view.update(cx, |t, cx| t.show_fixture(thread, unread_from, cx));
        }
    }
    (screen, messenger)
}

pub fn notifications_view(messenger: &Entity<Messenger>, cx: &mut App) -> AnyView {
    let m = messenger.clone();
    cx.new(|_| Notifications::fixture(m, notifications()))
        .into()
}

/// The direct conversation of the polish-dm-* images: ana (signed in) and
/// lockjaw, two messages a minute apart, nobody else.
pub fn polish_dm(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<MessagesScreen> {
    const DM: &str = "c-lockjaw";
    let ana = Person {
        username: "ana".into(),
        ..me()
    };
    let lockjaw = Person {
        avatar: None,
        owner: false,
        ..lockjaw()
    };
    let first = today(7, 45);
    let row = Conversation {
        id: DM.into(),
        name: "lockjaw".into(),
        kind: Kind::Direct,
        last_message: Some("second thing right after".into()),
        last_message_at: Some(now() - 2 * 60),
        last_message_id: Some(2),
        last_system: false,
        last_sender_id: Some(2),
        last_sender: Some("lockjaw".into()),
        unread: 0,
        presence: Some(Presence::Online),
        pinned: false,
        muted: false,
        archived: false,
        mention: false,
        participants: vec![ana.clone(), lockjaw.clone()],
        primary: Some(lockjaw.clone()),
    };
    let mut thread = direct_thread(DM, lockjaw.clone());
    thread.participants = vec![ana.clone(), lockjaw.clone()];
    thread.messages = vec![
        message(1, &lockjaw, first, "first thing"),
        message(2, &lockjaw, first + 60, "second thing right after"),
    ];
    let state2 = state.clone();
    let messenger = cx.new(|cx| {
        Messenger::fixture(
            User {
                id: 1,
                username: "ana".into(),
            },
            state2,
            vec![row],
            People::default(),
            cx,
        )
    });
    let (screen, _) = screen_over(state, messenger, Some((DM, thread, None)), window, cx);
    screen
}
