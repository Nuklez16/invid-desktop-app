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
