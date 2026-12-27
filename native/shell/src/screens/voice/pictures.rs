//! Pictures for Voice mode, fetched once each and kept as window images:
//! website avatars, the server's emoji and category pictures, and the
//! attachments of the channel on screen (decoded by the core, with bounds).
use gpui::{Context, RenderImage, Task};
use invid_core::avatars::{Avatar, Avatars};
use std::{collections::HashMap, sync::Arc};

enum Picture {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    Failed,
}

pub struct Pictures {
    avatars: Option<Avatars>,
    all: HashMap<String, Picture>,
}

/// A decoded picture as a window image.
pub fn image(avatar: &Avatar) -> Option<Arc<RenderImage>> {
    crate::video_frame(avatar.width, avatar.height, avatar.bgra())
}

impl Pictures {
    pub fn new(avatars: Option<Avatars>) -> Self {
        Self {
            avatars,
            all: HashMap::new(),
        }
    }

    /// A picture already fetched under `key`, or None.
    pub fn ready(&self, key: &str) -> Option<Arc<RenderImage>> {
        match self.all.get(key)? {
            Picture::Ready(image) => Some(image.clone()),
            _ => None,
        }
    }

    /// Fetched, being fetched, or failed.
    pub fn known(&self, key: &str) -> bool {
        self.all.contains_key(key)
    }

    pub fn failed(&self, key: &str) -> bool {
        matches!(self.all.get(key), Some(Picture::Failed))
    }

    /// Puts a picture in, for previews and pictures decoded elsewhere.
    pub fn insert(&mut self, key: String, image: Option<Arc<RenderImage>>) {
        self.all
            .insert(key, image.map_or(Picture::Failed, Picture::Ready));
    }

    /// A website avatar, starting its fetch the first time; None draws the
    /// default picture meanwhile.
    pub fn avatar(
        &mut self,
        url: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let url = url?;
        if self.all.contains_key(url) {
            return self.ready(url);
        }
        let avatars = self.avatars.as_ref()?;
        if let Some(cached) = avatars.cached(url) {
            let picture = image(&cached);
            self.insert(url.to_owned(), picture.clone());
            return picture;
        }
        let job = avatars.fetch(url);
        let key = url.to_owned();
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pictures, cx| {
                pictures.insert(key, result.ok().and_then(|a| image(&a)));
                cx.notify();
            });
        });
        self.all.insert(url.to_owned(), Picture::Loading(task));
        None
    }

    /// A picture from anywhere else (the voice session), fetched once with
    /// `fetch` under `key`.
    pub fn fetch<F>(
        &mut self,
        key: &str,
        fetch: impl FnOnce() -> Option<F>,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>>
    where
        F: std::future::Future<Output = Option<Arc<RenderImage>>> + 'static,
    {
        if self.all.contains_key(key) {
            return self.ready(key);
        }
        let job = fetch()?;
        let owned = key.to_owned();
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pictures, cx| {
                pictures.insert(owned, result);
                cx.notify();
            });
        });
        self.all.insert(key.to_owned(), Picture::Loading(task));
        None
    }
}

/// A custom emoji's key among one server's pictures.
pub fn emoji_key(id: &str) -> String {
    format!("emoji:{id}")
}

/// The key of a server's own picture: two servers number theirs alike.
pub fn on_server(address: &str, key: &str) -> String {
    format!("{address}|{key}")
}

/// A custom emoji or category picture from the server on screen, fetched
/// once under `key`; None until it has come (and when it could not).
pub fn server_picture(
    session: &gpui::Entity<super::session::VoiceSession>,
    picture: invid_core::text::ServerPicture,
    key: &str,
    cx: &mut gpui::App,
) -> Option<Arc<RenderImage>> {
    let pictures = session.read(cx).pictures.clone();
    let address = session.read(cx).viewed_address();
    let key = &on_server(&address, key);
    if pictures.read(cx).known(key) {
        return pictures.read(cx).ready(key);
    }
    let (command, reply) = invid_core::voice::Command::picture(picture);
    session.read(cx).send_to(&address, command);
    pictures.update(cx, |p, cx| {
        p.fetch(
            key,
            || Some(async move { reply.await.ok()?.ok().and_then(|a| image(&a)) }),
            cx,
        )
    })
}

/// A custom emoji's picture by its name, when the server has one by that name.
pub fn custom_emoji(
    session: &gpui::Entity<super::session::VoiceSession>,
    emojis: &[invid_core::community::Emoji],
    name: &str,
    cx: &mut gpui::App,
) -> Option<Arc<RenderImage>> {
    let emoji = emojis.iter().find(|e| e.name == name)?;
    server_picture(
        session,
        invid_core::text::ServerPicture::Emoji(emoji.id.clone()),
        &emoji_key(&emoji.id),
        cx,
    )
}
