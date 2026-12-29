//! Sending from a conversation: the box empties at once, the message waits
//! as a pending row with its photos, and the website's message takes its
//! place (`messages::outbox`).
use super::*;
use crate::outbox::Stage;
use crate::state::AppState;
use futures_channel::oneshot;
use gpui::{TestAppContext, VisualTestContext};
use invid_core::{
    account::User,
    inbox::{Kind, People},
};
use std::cell::RefCell;

const ME: u64 = 7;
const ID: &str = "c1";

/// A send the test answers: its client id, what it sends, and the answer.
struct Job {
    client: String,
    draft: DmDraft,
    answer: Option<oneshot::Sender<Result<Message, Error>>>,
}

type Jobs = Rc<RefCell<Vec<Job>>>;

fn person(id: u64, name: &str) -> Person {
    Person {
        id,
        username: name.into(),
        avatar: None,
        presence: None,
        last_seen: None,
        is_me: id == ME,
        owner: false,
    }
}

fn message(id: u64, from: &Person, text: &str) -> Message {
    Message {
        id,
        text: text.into(),
        deleted: false,
        edited_at: None,
        media: Vec::new(),
        sender_id: Some(from.id),
        sender: Some(from.username.clone()),
        sender_avatar: None,
        created_at: chrono_now() - 600,
        system: false,
        client_msg_id: None,
        reactions: Vec::new(),
        reply_to: None,
        pending_attachments: 0,
    }
}

fn thread(messages: Vec<Message>) -> Thread {
    Thread {
        id: ID.into(),
        name: "ana".into(),
        kind: Kind::Direct,
        participants: vec![person(ME, "sam"), person(1, "ana")],
        messages,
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
        reactions: Vec::new(),
    }
}

/// A photo as one pasted or chosen.
fn photo() -> Photo {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(40, 30, image::Rgba([200, 30, 60, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    Photo::from_bytes(png.into_inner()).unwrap()
}

/// The conversation open with one message from ana, the keyboard in its
/// box, and sends answered by the test.
fn open(
    cx: &mut TestAppContext,
) -> (
    Entity<ThreadView>,
    Entity<Messenger>,
    Jobs,
    &mut VisualTestContext,
) {
    cx.update(crate::ui::init);
    let state = cx.new(|_| AppState::default());
    let me = User {
        id: ME,
        username: "sam".into(),
    };
    let messenger = cx.new(|cx| Messenger::fixture(me, state, Vec::new(), People::default(), cx));
    let jobs: Jobs = Rc::default();
    let queued = jobs.clone();
    messenger.update(cx, |m, _| {
        m.active = Some(ID.into());
        m.send_hook = Some(Rc::new(move |_, client, draft| {
            let (tx, rx) = oneshot::channel();
            queued.borrow_mut().push(Job {
                client: client.to_owned(),
                draft: draft.clone(),
                answer: Some(tx),
            });
            Box::pin(async move { rx.await.unwrap_or(Err(Error::Cancelled)) })
        }));
    });
    let m = messenger.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = ThreadView::new(ID.into(), m, window, cx);
        view.show_fixture(thread(vec![message(1, &person(1, "ana"), "hi")]), None, cx);
        view
    });
    focus_box(&view, cx);
    cx.run_until_parked();
    (view, messenger, jobs, cx)
}

fn focus_box(view: &Entity<ThreadView>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let focus = view.read(cx).composer.focus_handle(cx);
        window.focus(&focus, cx);
    });
}

fn frame(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

/// The website answers the send numbered `n`.
fn answer(jobs: &Jobs, n: usize, result: Result<Message, Error>, cx: &mut VisualTestContext) {
    let tx = jobs.borrow_mut()[n].answer.take().expect("answered once");
    let _ = tx.send(result);
    cx.run_until_parked();
}

/// What the website makes of a send: its message, with a photo when sent
/// with one.
fn saved(id: u64, text: &str, photos: usize) -> Message {
    let mut m = message(id, &person(ME, "sam"), text);
    m.media = (0..photos)
        .map(|n| Media {
            path: Some(format!("/mobile/messages/media/p{id}-{n}.png")),
            attachment_id: Some(id * 10 + n as u64),
            kind: MediaKind::Image,
            url: None,
            duration_ms: None,
            waveform: Vec::new(),
        })
        .collect();
    m
}

fn stages(messenger: &Entity<Messenger>, cx: &mut VisualTestContext) -> Vec<Stage> {
    messenger.read_with(cx, |m, _| {
        m.pending(ID).iter().map(|p| p.stage.clone()).collect()
    })
}

/// The conversation's rows by text, and whether each is pending.
fn rows(view: &Entity<ThreadView>, cx: &mut VisualTestContext) -> Vec<(String, bool)> {
    view.read_with(cx, |t, _| {
        t.entries
            .iter()
            .map(|e| (e.message.text.clone(), e.sending))
            .collect()
    })
}

fn composer(view: &Entity<ThreadView>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |t, cx| t.composer.read(cx).value().to_owned())
}

#[gpui::test]
fn enter_empties_the_box_and_shows_the_photo_pending(cx: &mut TestAppContext) {
    let (view, messenger, jobs, cx) = open(cx);
    view.update(cx, |t, cx| {
        t.fixture_attach(vec![("photo.png".into(), photo())], "look", cx)
    });
    let decoded = view.read_with(cx, |t, _| t.pending[0].image.clone().unwrap());
    cx.simulate_keystrokes("enter");
    // The box is empty at once: the text and the photo's tile.
    assert_eq!(composer(&view, cx), "");
    assert!(view.read_with(cx, |t, _| t.pending.is_empty()));
    assert_eq!(jobs.borrow().len(), 1);
    assert_eq!(jobs.borrow()[0].draft.text, "look");
    assert_eq!(jobs.borrow()[0].draft.photos.len(), 1);
    // Enter again has nothing to send.
    cx.simulate_keystrokes("enter");
    assert_eq!(jobs.borrow().len(), 1);
    // The pending row, with the photo as decoded here.
    frame(cx);
    assert_eq!(
        rows(&view, cx),
        [("hi".into(), false), ("look".into(), true)]
    );
    assert_eq!(stages(&messenger, cx), [Stage::Uploading(0)]);
    assert!(cx.debug_bounds("pending-picture").is_some());
    // How far it has got, then the website asked to send it.
    let client = jobs.borrow()[0].client.clone();
    messenger.update(cx, |m, cx| m.send_progress(ID, &client, 42, cx));
    assert_eq!(stages(&messenger, cx), [Stage::Uploading(42)]);
    messenger.update(cx, |m, cx| m.send_progress(ID, &client, 100, cx));
    assert_eq!(stages(&messenger, cx), [Stage::Confirming]);
    // The website's message takes its place: one row, its photo the one
    // already decoded.
    answer(&jobs, 0, Ok(saved(50, "look", 1)), cx);
    frame(cx);
    assert_eq!(
        rows(&view, cx),
        [("hi".into(), false), ("look".into(), false)]
    );
    assert!(stages(&messenger, cx).is_empty());
    view.read_with(cx, |t, _| {
        let sent = t.entries.last().unwrap();
        assert_eq!(sent.message.id, 50);
        assert_eq!(sent.message.client_msg_id.as_deref(), Some(client.as_str()));
        let key = media_key(&sent.message.media[0]).unwrap();
        assert!(matches!(
            t.pictures.get(&key),
            Some(Picture::Ready(image, _)) if Arc::ptr_eq(image, &decoded)
        ));
    });
    assert!(cx.debug_bounds("pending-picture").is_none());
    // The next fetch brings the same message: still one row.
    view.update(cx, |t, cx| {
        let mut again = saved(50, "look", 1);
        again.client_msg_id = Some(client.clone());
        t.loaded(thread(vec![message(1, &person(1, "ana"), "hi"), again]), cx)
    });
    assert_eq!(
        rows(&view, cx),
        [("hi".into(), false), ("look".into(), false)]
    );
}

#[gpui::test]
fn a_message_that_could_not_be_sent_offers_retry_and_remove(cx: &mut TestAppContext) {
    let (view, messenger, jobs, cx) = open(cx);
    view.update(cx, |t, cx| {
        t.fixture_attach(vec![("photo.png".into(), photo())], "", cx)
    });
    cx.simulate_keystrokes("enter");
    answer(&jobs, 0, Err(Error::TooMany(5)), cx);
    let reason = "Too many requests. Try again in 5 seconds.";
    assert_eq!(stages(&messenger, cx), [Stage::Failed(Some(reason.into()))]);
    // Nothing goes back in the box.
    assert_eq!(composer(&view, cx), "");
    assert!(view.read_with(cx, |t, _| t.pending.is_empty()));
    frame(cx);
    let retry = cx.debug_bounds("pending-retry").expect("Retry");
    assert!(cx.debug_bounds("pending-remove").is_some());
    cx.simulate_click(retry.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    // Sent again, without the box, under the same client id.
    assert_eq!(jobs.borrow().len(), 2);
    assert_eq!(jobs.borrow()[1].client, jobs.borrow()[0].client);
    assert_eq!(jobs.borrow()[1].draft.photos.len(), 1);
    assert_eq!(stages(&messenger, cx), [Stage::Uploading(0)]);
    answer(&jobs, 1, Ok(saved(51, "", 1)), cx);
    assert!(stages(&messenger, cx).is_empty());
    assert_eq!(rows(&view, cx), [("hi".into(), false), ("".into(), false)]);
    // Remove takes a failed one away.
    focus_box(&view, cx);
    cx.simulate_input("second");
    cx.simulate_keystrokes("enter");
    answer(&jobs, 2, Err(Error::Network), cx);
    frame(cx);
    let remove = cx.debug_bounds("pending-remove").expect("Remove");
    cx.simulate_click(remove.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(stages(&messenger, cx).is_empty());
    assert_eq!(rows(&view, cx).len(), 2);
    assert_eq!(jobs.borrow().len(), 3);
    assert_eq!(composer(&view, cx), "");
}

#[gpui::test]
fn messages_sent_quickly_go_one_at_a_time_in_order(cx: &mut TestAppContext) {
    let (view, messenger, jobs, cx) = open(cx);
    cx.simulate_input("one");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("two");
    cx.simulate_keystrokes("enter");
    assert_eq!(composer(&view, cx), "");
    // The second waits for the first.
    assert_eq!(jobs.borrow().len(), 1);
    assert_eq!(stages(&messenger, cx), [Stage::Confirming, Stage::Queued]);
    assert_eq!(
        rows(&view, cx),
        [
            ("hi".into(), false),
            ("one".into(), true),
            ("two".into(), true)
        ]
    );
    answer(&jobs, 0, Ok(saved(60, "one", 0)), cx);
    assert_eq!(jobs.borrow().len(), 2);
    assert_eq!(jobs.borrow()[1].draft.text, "two");
    assert_eq!(
        rows(&view, cx),
        [
            ("hi".into(), false),
            ("one".into(), false),
            ("two".into(), true)
        ]
    );
}

#[gpui::test]
fn the_box_has_no_formatting(cx: &mut TestAppContext) {
    let (view, _, jobs, cx) = open(cx);
    cx.simulate_input("**bold** ```x");
    view.read_with(cx, |t, cx| assert!(t.composer.read(cx).styles().is_empty()));
    // Nor code blocks to stay in.
    cx.simulate_keystrokes("enter");
    assert_eq!(jobs.borrow()[0].draft.text, "**bold** ```x");
}

#[gpui::test]
fn leaving_the_conversation_keeps_what_is_on_its_way(cx: &mut TestAppContext) {
    let (view, messenger, jobs, cx) = open(cx);
    cx.simulate_input("on its way");
    cx.simulate_keystrokes("enter");
    let client = jobs.borrow()[0].client.clone();
    drop(view);
    // Opened again: the message is still pending at the end.
    let m = messenger.clone();
    let again = cx.new_window_entity(|window, cx| {
        let mut view = ThreadView::new(ID.into(), m, window, cx);
        view.show_fixture(thread(vec![message(1, &person(1, "ana"), "hi")]), None, cx);
        view
    });
    assert_eq!(
        rows(&again, cx),
        [("hi".into(), false), ("on its way".into(), true)]
    );
    // The website lists it before answering: one row, never two.
    let mut listed = saved(70, "on its way", 0);
    listed.client_msg_id = Some(client);
    again.update(cx, |t, cx| {
        t.loaded(
            thread(vec![message(1, &person(1, "ana"), "hi"), listed]),
            cx,
        )
    });
    assert_eq!(
        rows(&again, cx),
        [("hi".into(), false), ("on its way".into(), false)]
    );
    answer(&jobs, 0, Ok(saved(70, "on its way", 0)), cx);
    assert_eq!(
        rows(&again, cx),
        [("hi".into(), false), ("on its way".into(), false)]
    );
    assert!(stages(&messenger, cx).is_empty());
}

#[gpui::test]
fn one_given_up_on_but_listed_by_the_website_is_dropped(cx: &mut TestAppContext) {
    let (view, messenger, jobs, cx) = open(cx);
    cx.simulate_input("lost answer");
    cx.simulate_keystrokes("enter");
    let client = jobs.borrow()[0].client.clone();
    // The answer was lost, but the website kept it.
    answer(&jobs, 0, Err(Error::Network), cx);
    assert!(matches!(stages(&messenger, cx)[..], [Stage::Failed(_)]));
    let mut listed = saved(80, "lost answer", 0);
    listed.client_msg_id = Some(client);
    view.update(cx, |t, cx| {
        t.loaded(
            thread(vec![message(1, &person(1, "ana"), "hi"), listed]),
            cx,
        )
    });
    assert_eq!(
        rows(&view, cx),
        [("hi".into(), false), ("lost answer".into(), false)]
    );
    // Nothing left to retry: later listings without it can't bring it back.
    assert!(stages(&messenger, cx).is_empty());
    assert_eq!(jobs.borrow().len(), 1);
}

#[gpui::test]
fn the_toolbar_over_the_row_above_keeps_the_pointer(cx: &mut TestAppContext) {
    let (view, _, _, cx) = open(cx);
    let ana = person(1, "ana");
    view.update(cx, |t, cx| {
        let all = (1..=3).map(|id| message(id, &ana, &format!("line {id}")));
        t.loaded(thread(all.collect()), cx)
    });
    frame(cx);
    let hovered = |i: usize, cx: &mut VisualTestContext| {
        view.read_with(cx, |t, _| t.hovered.contains(&key_of(&t.entries[i])))
    };
    let row = |i: usize, cx: &mut VisualTestContext| {
        view.read_with(cx, |t, _| {
            let ix = ix_of(&t.keys, &key_of(&t.entries[i]));
            t.list.bounds_for_item(ix).expect("the row is drawn")
        })
    };
    let point_at = |at: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        frame(cx);
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(400));
        frame(cx);
    };
    let last = row(2, cx);
    point_at(last.center(), cx);
    assert!(hovered(2, cx));
    let bar = cx.debug_bounds("message-actions").expect("the toolbar");
    assert!(bar.top() < last.top() && bar.bottom() > last.top());
    let above = gpui::point(bar.left() + gpui::px(2.), bar.top() + gpui::px(2.));
    assert!(row(1, cx).contains(&above));
    point_at(above, cx);
    assert!(hovered(2, cx));
    // Beside it the row above is the one pointed at.
    point_at(gpui::point(bar.left() - gpui::px(20.), above.y), cx);
    assert!(hovered(1, cx));
}

/// The conversation as a group of sam (this account), ana and lo.
fn group(messages: Vec<Message>) -> Thread {
    Thread {
        kind: Kind::Group,
        participants: vec![person(ME, "sam"), person(1, "ana"), person(2, "lo-gan")],
        ..thread(messages)
    }
}

#[gpui::test]
fn members_names_in_a_groups_box_look_as_in_its_messages(cx: &mut TestAppContext) {
    let (view, _, jobs, cx) = open(cx);
    let tinted = |cx: &mut VisualTestContext| -> Vec<String> {
        view.read_with(cx, |t, cx| {
            let field = t.composer.read(cx);
            let styles = field.styles().iter();
            assert!(styles.clone().all(|(_, s)| s.colour == Some(theme::WARN)));
            let words = styles.map(|(r, _)| field.value()[r.clone()].to_owned());
            words.collect()
        })
    };
    // Between two people names are only text.
    cx.simulate_input("@ana ");
    assert!(tinted(cx).is_empty());
    view.update(cx, |t, cx| t.loaded(group(Vec::new()), cx));
    cx.run_until_parked();
    assert_eq!(tinted(cx), ["@ana"]);
    cx.simulate_input("and @lo");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(composer(&view, cx), "@ana and @lo-gan ");
    assert_eq!(tinted(cx), ["@ana", "@lo-gan"]);
    cx.simulate_input("and @nobody");
    assert_eq!(tinted(cx), ["@ana", "@lo-gan"]);
    // It is the text itself: a letter at a time.
    cx.simulate_keystrokes("enter");
    assert_eq!(jobs.borrow()[0].draft.text, "@ana and @lo-gan and @nobody");
}

/// The conversation with the window's menus, as the app's root shows them.
struct Host(Entity<ThreadView>);

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.0.clone())
            .children(context_menu::render_host(window, cx))
    }
}

#[gpui::test]
fn a_members_name_in_a_group_message_opens_their_card(cx: &mut TestAppContext) {
    let (view, _, _, cx) = open(cx);
    cx.update(|window, cx| window.replace_root(cx, |_, _| Host(view.clone())));
    view.update(cx, |t, cx| {
        let text = "ask @lo-gan or @nobody";
        t.loaded(group(vec![message(1, &person(1, "ana"), text)]), cx)
    });
    frame(cx);
    let row = view.read_with(cx, |t, _| {
        let ix = ix_of(&t.keys, &key_of(&t.entries[0]));
        t.list.bounds_for_item(ix).expect("the row is drawn")
    });
    let mut found = Vec::new();
    for y in 1..(row.size.height.as_f32() / 5.) as usize {
        for x in 1..100 {
            let at = row.origin + point(gpui::px(x as f32 * 5.), gpui::px(y as f32 * 5.));
            cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
            if let Some(n) = view.read_with(cx, |t, _| t.selection.over(0)) {
                assert_eq!(n, 0);
                found.push(at);
            }
        }
    }
    let at = found[found.len() / 2];
    cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    frame(cx);
    cx.simulate_click(at, gpui::Modifiers::none());
    frame(cx);
    assert!(cx.update(|_, cx| context_menu::opened("profile-card-dm-mention-1-0", cx)));
    view.update(cx, |t, cx| {
        assert!(t.selection.is_empty());
        let card = t.mentioned(2, cx).unwrap();
        assert_eq!((card.id, card.name.as_str()), (2, "lo-gan"));
        assert!(t.mentioned(9, cx).is_none());
    });
}

/// Going back to a conversation shows it as it was left, earlier pages
/// included, before the website answers; "Seen" then moves from the live
/// update alone.
#[gpui::test]
fn a_conversation_left_is_shown_at_once_when_opened_again(cx: &mut TestAppContext) {
    let (_view, messenger, _jobs, cx) = open(cx);
    let ana = person(1, "ana");
    let me = person(ME, "sam");
    let other = "c2".to_owned();
    let (id, m) = (other.clone(), messenger.clone());
    let first = cx.update(|window, cx| {
        cx.new(|cx| {
            let mut view = ThreadView::new(id, m, window, cx);
            let mut t = thread(vec![message(5, &ana, "newer"), message(6, &me, "mine")]);
            t.id = "c2".into();
            view.show_fixture(t, None, cx);
            logic::prepend(&mut view.entries, vec![message(4, &ana, "older")]);
            view
        })
    });
    assert!(messenger.read_with(cx, |m, _| m.kept.ids().is_empty()));
    drop(first);
    cx.update(|_, _| {});
    assert_eq!(messenger.read_with(cx, |m, _| m.kept.ids().join(",")), "c2");

    let (id, m) = (other.clone(), messenger.clone());
    let again = cx.update(|window, cx| cx.new(|cx| ThreadView::new(id, m, window, cx)));
    again.update(cx, |t, cx| {
        let ids: Vec<u64> = t.entries.iter().map(|e| e.message.id).collect();
        assert_eq!(ids, [4, 5, 6]);
        assert!(t.thread.is_some() && !t.lines.is_empty());
        assert_eq!(t.seen(cx), Some((false, "Sent".into())));
        t.seen_moved(&[(1, 6)], cx);
        assert_eq!(t.seen(cx), Some((true, "Seen".into())));
        // An older report takes nothing back.
        t.seen_moved(&[(1, 5)], cx);
        assert_eq!(t.seen(cx), Some((true, "Seen".into())));
        // More than a page arrived meanwhile: what was kept goes, and
        // loads again as earlier messages.
        let mut newest = thread(vec![message(90, &ana, "much later")]);
        newest.id = "c2".into();
        newest.has_more = true;
        t.loaded(newest, cx);
        let ids: Vec<u64> = t.entries.iter().map(|e| e.message.id).collect();
        assert_eq!(ids, [90]);
        assert!(t.has_more);
    });
    // A conversation that is gone is not kept.
    again.update(cx, |t, cx| t.failed(Error::Gone, cx));
    drop(again);
    cx.update(|_, _| {});
    assert!(messenger.read_with(cx, |m, _| m.kept.ids().is_empty()));
}

#[test]
fn only_the_latest_conversations_and_messages_are_kept() {
    use crate::screens::messages::kept::{Kept, KeptThreads};
    let ana = person(1, "ana");
    let kept = |messages: u64| Kept {
        thread: thread(Vec::new()),
        messages: (1..=messages).map(|id| message(id, &ana, "x")).collect(),
        has_more: false,
        photos: HashMap::new(),
    };
    let mut all = KeptThreads::default();
    for n in 0..10 {
        all.put(format!("c{n}"), kept(3), |_| Vec::new());
    }
    // Left again: it moves to the newest end instead of showing twice.
    all.put("c4".into(), kept(500), |_| Vec::new());
    assert_eq!(all.ids(), ["c2", "c3", "c5", "c6", "c7", "c8", "c9", "c4"]);
    let long = all.take("c4").unwrap();
    assert_eq!(long.messages.len(), 200);
    assert_eq!(long.messages[0].id, 301);
    assert!(long.has_more);
    assert!(all.take("c4").is_none());
    assert!(!all.take("c5").unwrap().has_more);
}
