//! Direct messages on their way (`crate::outbox`): kept by the Messenger
//! per conversation, so leaving a conversation and coming back loses and
//! repeats nothing, and sent one at a time in the order written. They are
//! kept in memory only: quitting the app drops any still pending.
use super::model::{Messenger, inbox_error};
use crate::outbox::{Outbox, Stage};
use futures_util::{StreamExt as _, future::LocalBoxFuture};
use gpui::{Context, RenderImage};
use invid_core::inbox::{Error, Message, Photo, VoiceNote};
use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

/// A photo going with a message, and its picture decoded for the window
/// (at the size messages show photos), shown while it goes and kept for
/// the sent message.
#[derive(Clone)]
pub struct PendingPhoto {
    /// The composer's key for it, while it is still being decoded.
    pub key: String,
    pub photo: Photo,
    pub image: Option<Arc<RenderImage>>,
}

/// What a pending direct message sends.
#[derive(Clone)]
pub struct DmDraft {
    pub text: String,
    pub reply: Option<Message>,
    pub photos: Vec<PendingPhoto>,
    pub note: Option<VoiceNote>,
    /// When it was written, in seconds: where it sits in the conversation.
    pub created_at: i64,
    /// The message the website made of it, once Sent: the open
    /// conversation puts it in the pending one's place.
    pub sent: Option<Message>,
}

impl DmDraft {
    pub fn new(text: String, reply: Option<Message>, created_at: i64) -> Self {
        Self {
            text,
            reply,
            photos: Vec::new(),
            note: None,
            created_at,
            sent: None,
        }
    }
}

/// Pending messages of one conversation, by client message id.
pub type DmOutbox = Outbox<String, DmDraft>;

/// Sends a draft some other way than through the website (tests and the
/// preview): `(conversation, client id, draft)`.
pub type SendHook =
    Rc<dyn Fn(&str, &str, &DmDraft) -> LocalBoxFuture<'static, Result<Message, Error>>>;

impl Messenger {
    /// Pending messages of a conversation, oldest first.
    pub fn pending(&self, conversation: &str) -> &[crate::outbox::Pending<String, DmDraft>] {
        self.outbox.get(conversation).map_or(&[], |out| out.items())
    }

    /// Sends a message written in a conversation once those before it have
    /// gone. It shows at once as pending (`pending`).
    pub fn queue_send(
        &mut self,
        conversation: String,
        client: String,
        draft: DmDraft,
        cx: &mut Context<Self>,
    ) {
        self.outbox
            .entry(conversation.clone())
            .or_default()
            .push(client, draft);
        self.pump(&conversation, cx);
        cx.notify();
    }

    /// Retry on a message that couldn't be sent.
    pub fn retry_send(&mut self, conversation: &str, client: &str, cx: &mut Context<Self>) {
        let retried = self
            .outbox
            .get_mut(conversation)
            .is_some_and(|out| out.retry(&client.to_owned()));
        if retried {
            self.pump(conversation, cx);
            cx.notify();
        }
    }

    /// Remove on a message that couldn't be sent, or a sent one now shown
    /// as the website's.
    pub fn remove_send(&mut self, conversation: &str, client: &str, cx: &mut Context<Self>) {
        if let Some(out) = self.outbox.get_mut(conversation) {
            let gone = out
                .get(&client.to_owned())
                .is_some_and(|p| !p.stage.going());
            if gone {
                out.remove(&client.to_owned());
            }
            if out.is_empty() {
                self.outbox.remove(conversation);
            }
            cx.notify();
        }
    }

    /// A photo sent before it was decoded now has its picture.
    pub fn photo_decoded(
        &mut self,
        conversation: &str,
        key: &str,
        image: Option<Arc<RenderImage>>,
    ) {
        let photos = self
            .outbox
            .get_mut(conversation)
            .into_iter()
            .flat_map(|out| out.items_mut())
            .flat_map(|p| p.draft.photos.iter_mut());
        for photo in photos.filter(|p| p.key == key) {
            photo.image = image.clone();
        }
    }

    /// Sets a pending message's stage directly: the preview's states.
    pub fn fixture_stage(&mut self, conversation: &str, client: &str, stage: Stage) {
        if let Some(p) = self
            .outbox
            .get_mut(conversation)
            .and_then(|out| out.get_mut(&client.to_owned()))
        {
            p.stage = stage;
        }
    }

    /// Starts the next pending message of a conversation, if none is going.
    fn pump(&mut self, conversation: &str, cx: &mut Context<Self>) {
        let Some(next) = self.outbox.get_mut(conversation).and_then(|o| o.start()) else {
            return;
        };
        let (client, draft) = (next.key.clone(), next.draft.clone());
        // Only photos say how far they have got: anything else is a
        // spinner until the website has it.
        if draft.photos.is_empty() {
            next.stage = Stage::Confirming;
        }
        let id = conversation.to_owned();
        let (progress, mut heard) = futures_channel::mpsc::unbounded::<u8>();
        let job: LocalBoxFuture<'static, Result<Message, Error>> = if let Some(hook) =
            self.send_hook.clone()
        {
            hook(&id, &client, &draft)
        } else if let Some(inbox) = self.inbox().cloned() {
            let reply = draft.reply.as_ref().map(|r| r.id);
            if let Some(note) = draft.note.clone() {
                Box::pin(inbox.send_voice_note(self.me.id, id.clone(), note, reply, client.clone()))
            } else if draft.photos.is_empty() {
                Box::pin(inbox.send_as(id.clone(), draft.text.clone(), reply, client.clone()))
            } else {
                // Heard on the website's connection; passed to the
                // window a percent at a time.
                let last = AtomicU8::new(0);
                let tell: invid_core::account::UploadProgress =
                    Arc::new(move |sent: u64, total: u64| {
                        let percent = (sent * 100).checked_div(total).unwrap_or(0).min(100) as u8;
                        if last.swap(percent, Ordering::Relaxed) != percent {
                            let _ = progress.unbounded_send(percent);
                        }
                    });
                Box::pin(inbox.send_photos(
                    self.me.id,
                    id.clone(),
                    draft.text.clone(),
                    reply,
                    client.clone(),
                    draft.photos.iter().map(|p| p.photo.clone()).collect(),
                    Some(tell),
                ))
            }
        } else {
            Box::pin(async { Err(Error::SignedOut) })
        };
        let (conversation, key) = (id.clone(), client.clone());
        cx.spawn(async move |this, cx| {
            while let Some(percent) = heard.next().await {
                let _ = this.update(cx, |m, cx| {
                    m.send_progress(&conversation, &key, percent, cx)
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |m, cx| m.send_finished(&id, &client, result, cx));
        })
        .detach();
    }

    /// More of a pending message's photos has gone up; all of them is the
    /// website being asked to send it.
    pub fn send_progress(
        &mut self,
        conversation: &str,
        client: &str,
        percent: u8,
        cx: &mut Context<Self>,
    ) {
        let Some(out) = self.outbox.get_mut(conversation) else {
            return;
        };
        let key = client.to_owned();
        let changed = if percent >= 100 {
            out.progress(&key, 100);
            out.uploaded(&key)
        } else {
            out.progress(&key, percent)
        };
        if changed {
            cx.notify();
        }
    }

    /// The website answered: Sent with its message, or Failed with why. The
    /// next pending message goes either way.
    pub fn send_finished(
        &mut self,
        conversation: &str,
        client: &str,
        result: Result<Message, Error>,
        cx: &mut Context<Self>,
    ) {
        let reason = result.as_ref().err().map(|e| inbox_error(cx, *e));
        let Some(out) = self.outbox.get_mut(conversation) else {
            return;
        };
        let key = client.to_owned();
        match result {
            Ok(mut saved) => {
                saved.client_msg_id = Some(key.clone());
                if out.sent(&key)
                    && let Some(p) = out.get_mut(&key)
                {
                    p.draft.sent = Some(saved);
                }
                // Nobody has the conversation open to show it: the next
                // fetch of it will.
                if self.active.as_deref() != Some(conversation) {
                    out.remove(&key);
                }
                if out.is_empty() {
                    self.outbox.remove(conversation);
                }
                if self.backend.is_some() {
                    self.changed(cx);
                }
            }
            Err(_) => {
                out.failed(&key, reason);
            }
        }
        self.pump(conversation, cx);
        cx.notify();
    }
}
