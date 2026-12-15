use super::{Open, ServerList, can_reply};
use crate::focus::KeyboardButton as _;
use gpui::{
    App, AppContext, Context, Entity, IntoElement, ObjectFit, ParentElement, RenderImage, Styled,
    StyledImage, Task, div, img, prelude::*, px, rgb,
};
use image::{
    AnimationDecoder, Frame, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use invid_core::inbox::{Error, MAX_PHOTOS, Media, MediaKind, Photo, PhotoKind, client_msg_id};
use std::{io::Cursor, path::PathBuf, sync::Arc};

const MAX_SIDE: u32 = 8192;
const MAX_FRAME_PIXELS: u64 = 20_000_000;
const MAX_DECODED_PIXELS: u64 = 40_000_000;
const MAX_FRAMES: usize = 256;
const THUMB_SIDE: u32 = 112;
const VIEW_SIDE: u32 = 960;

#[derive(Default)]
pub(super) struct Attachments {
    owner: Arc<()>,
    files: Vec<Local>,
    preparing: Option<Task<()>>,
    pub(super) gallery: Option<Gallery>,
    pub(super) notice: &'static str,
    retry: Option<(String, Option<u64>, String)>,
}

impl Attachments {
    pub(super) fn has_files(&self) -> bool {
        !self.files.is_empty()
    }

    pub(super) fn preparing(&self) -> bool {
        self.preparing.is_some()
    }

    pub(super) fn sent(&mut self) {
        self.files.clear();
        self.retry = None;
        self.notice = "";
    }

    pub(super) fn outgoing(&mut self, text: &str, reply: Option<u64>) -> (String, Vec<Photo>) {
        let id = match &self.retry {
            Some((old_text, old_reply, id)) if text == old_text && reply == *old_reply => {
                id.clone()
            }
            _ => client_msg_id(),
        };
        self.retry = Some((text.to_owned(), reply, id.clone()));
        (
            id,
            self.files.iter().map(|file| file.photo.clone()).collect(),
        )
    }
}

struct Local {
    photo: Photo,
    preview: Entity<Arc<RenderImage>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    message: u64,
    index: usize,
    attachment: Option<u64>,
}

pub(super) struct Gallery {
    key: Key,
    request: Arc<()>,
    _load: Task<()>,
    loaded: Option<Local>,
    error: &'static str,
    saving: bool,
}

fn pictures(open: &Open) -> impl DoubleEndedIterator<Item = (Key, &Media)> {
    open.messages
        .iter()
        .filter(|message| can_reply(message))
        .flat_map(|message| {
            message
                .media
                .iter()
                .enumerate()
                .filter(|(_, file)| file.kind == MediaKind::Image)
                .map(|(index, file)| {
                    (
                        Key {
                            message: message.id,
                            index,
                            attachment: file.attachment_id,
                        },
                        file,
                    )
                })
        })
}

impl Open {
    pub(super) fn prune_gallery(&mut self) {
        if let Some(gallery) = &self.photos.gallery
            && !pictures(self).any(|(key, _)| key == gallery.key)
        {
            self.photos.gallery = None;
        }
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits
}

fn pixels((width, height): (u32, u32)) -> Option<u64> {
    let pixels = u64::from(width) * u64::from(height);
    (width <= MAX_SIDE && height <= MAX_SIDE && (1..=MAX_FRAME_PIXELS).contains(&pixels))
        .then_some(pixels)
}

fn bgra(mut image: RgbaImage, side: u32) -> RgbaImage {
    let size = image.width().max(image.height());
    if size > side {
        let width = (image.width() * side / size).max(1);
        let height = (image.height() * side / size).max(1);
        image =
            image::imageops::resize(&image, width, height, image::imageops::FilterType::Triangle);
    }
    for pixel in image.as_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image
}

fn animated<'a>(
    mut decoder: impl AnimationDecoder<'a> + ImageDecoder + 'a,
    side: u32,
    preview: bool,
) -> Option<Arc<RenderImage>> {
    let pixels = pixels(decoder.dimensions())?;
    decoder.set_limits(limits()).ok()?;
    let mut frames = Vec::new();
    for (index, frame) in decoder.into_frames().enumerate() {
        if index == MAX_FRAMES || (index as u64 + 1) * pixels > MAX_DECODED_PIXELS {
            return None;
        }
        let frame = frame.ok()?;
        if frames.is_empty() || !preview {
            let delay = frame.delay();
            let delay =
                if u64::from(delay.numer_denom_ms().0) < u64::from(delay.numer_denom_ms().1) * 20 {
                    image::Delay::from_numer_denom_ms(20, 1)
                } else {
                    delay
                };
            frames.push(Frame::from_parts(
                bgra(frame.into_buffer(), side),
                0,
                0,
                delay,
            ));
        }
    }
    (!frames.is_empty()).then(|| Arc::new(RenderImage::new(frames)))
}

fn decode(photo: &Photo, preview: bool) -> Option<Arc<RenderImage>> {
    let side = if preview { THUMB_SIDE } else { VIEW_SIDE };
    let bytes = Cursor::new(photo.as_bytes());
    let format = match photo.kind() {
        PhotoKind::Gif => return animated(GifDecoder::new(bytes).ok()?, side, preview),
        PhotoKind::Webp => {
            let decoder = WebPDecoder::new(bytes.clone()).ok()?;
            if decoder.has_animation() {
                return animated(decoder, side, preview);
            }
            ImageFormat::WebP
        }
        PhotoKind::Jpeg => ImageFormat::Jpeg,
        PhotoKind::Png => ImageFormat::Png,
    };
    let mut reader = ImageReader::with_format(bytes, format);
    reader.limits(limits());
    let decoder = reader.into_decoder().ok()?;
    pixels(decoder.dimensions())?;
    let image = image::DynamicImage::from_decoder(decoder)
        .ok()?
        .into_rgba8();
    Some(Arc::new(RenderImage::new([Frame::new(bgra(image, side))])))
}

/// Free the platform's atlas entries when a preview leaves the thread.
fn image_entity(image: Arc<RenderImage>, cx: &mut App) -> Entity<Arc<RenderImage>> {
    cx.new(|cx| {
        cx.on_release(|image: &mut Arc<RenderImage>, cx| cx.drop_image(image.clone(), None))
            .detach();
        image
    })
}

fn editable(view: &ServerList) -> bool {
    view.inbox.open
        && view.inbox.sending.is_none()
        && view.inbox.thread.as_ref().is_some_and(|open| {
            open.editing.is_none()
                && !open.photos.preparing()
                && open
                    .thread
                    .as_ref()
                    .is_some_and(|thread| !thread.blocked_either && !thread.account_deleted)
        })
}

impl ServerList {
    pub(super) fn choose_inbox_photos(&mut self, cx: &mut Context<Self>) {
        if !editable(self) {
            return;
        }
        let Some(open) = &self.inbox.thread else {
            return;
        };
        let owner = open.photos.owner.clone();
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Choose photos or GIFs".into()),
        });
        cx.spawn(async move |this, cx| {
            let response = dialog.await;
            let _ = this.update(cx, |view, cx| {
                if !view
                    .inbox
                    .thread
                    .as_ref()
                    .is_some_and(|open| Arc::ptr_eq(&open.photos.owner, &owner))
                {
                    return;
                }
                match response {
                    Ok(Ok(Some(paths))) => view.attach_inbox_photos(&paths, cx),
                    Ok(Ok(None)) => {}
                    _ => {
                        if let Some(open) = &mut view.inbox.thread {
                            open.photos.notice = "The file picker could not open.";
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn attach_inbox_photos(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if !editable(self) || paths.is_empty() {
            return;
        }
        let Some(open) = &mut self.inbox.thread else {
            return;
        };
        let capacity = MAX_PHOTOS - open.photos.files.len();
        if paths.len() > capacity {
            open.photos.notice = "Attach up to four photos or GIFs per message.";
            cx.notify();
            return;
        }
        let paths = paths.to_vec();
        let worker = cx.background_spawn(async move {
            paths
                .iter()
                .map(|path| {
                    let photo = Photo::read(path).ok()?;
                    let preview = decode(&photo, true)?;
                    Some((photo, preview))
                })
                .collect::<Option<Vec<_>>>()
        });
        let owner = open.photos.owner.clone();
        open.photos.notice = "Preparing photos…";
        open.photos.preparing = Some(cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |view, cx| {
                let Some(open) = view
                    .inbox
                    .thread
                    .as_mut()
                    .filter(|open| Arc::ptr_eq(&open.photos.owner, &owner))
                else {
                    return;
                };
                open.photos.preparing = None;
                if let Some(result) = result {
                    open.photos.notice = "";
                    open.photos
                        .files
                        .extend(result.into_iter().map(|(photo, image)| Local {
                            photo,
                            preview: image_entity(image, cx),
                        }));
                    open.photos.retry = None;
                } else {
                    open.photos.notice =
                        "Choose readable JPEG, PNG, WebP or GIF images up to 10 MiB each.";
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn inbox_photo_draft(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(open) = &self.inbox.thread else {
            return div();
        };
        let can_edit = editable(self);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(!open.photos.notice.is_empty(), |d| {
                d.child(open.photos.notice)
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .children(open.photos.files.iter().enumerate().map(|(index, file)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(img(file.preview.read(cx).clone()).w(px(80.)).h(px(56.)))
                            .when(can_edit, |d| {
                                d.child(
                                    div()
                                        .id(("remove-inbox-photo", index))
                                        .cursor_pointer()
                                        .child("Remove")
                                        .keyboard_button()
                                        .aria_label(format!("Remove photo {}", index + 1))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            if editable(v)
                                                && let Some(open) = &mut v.inbox.thread
                                                && index < open.photos.files.len()
                                            {
                                                open.photos.files.remove(index);
                                                open.photos.retry = None;
                                                open.photos.notice = "";
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                    })),
            )
            .when(can_edit && open.photos.files.len() < MAX_PHOTOS, |d| {
                d.child(
                    div()
                        .id("attach-inbox-photos")
                        .cursor_pointer()
                        .child("Attach photos or drop them here")
                        .keyboard_button()
                        .aria_label("Attach photos")
                        .on_click(cx.listener(|v, _, _, cx| v.choose_inbox_photos(cx))),
                )
            })
    }

    pub(super) fn inbox_gallery_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(open) = &self.inbox.thread else {
            return div();
        };
        let chosen = open
            .chosen
            .and_then(|index| open.messages.get(index))
            .map(|message| message.id);
        let selected = chosen.and_then(|id| pictures(open).find(|(key, _)| key.message == id));
        let entry = selected
            .or_else(|| pictures(open).next_back())
            .map(|(key, _)| key);
        div().when_some(entry, |d, key| {
            d.child(
                div()
                    .id("inbox-photo-gallery")
                    .cursor_pointer()
                    .child(if selected.is_some() {
                        "View message photos · Alt+G"
                    } else {
                        "Photo gallery · Alt+G"
                    })
                    .keyboard_button()
                    .aria_label(if selected.is_some() {
                        "View message photos"
                    } else {
                        "Photo gallery"
                    })
                    .on_click(cx.listener(move |v, _, _, cx| v.show_inbox_photo(key, cx))),
            )
        })
    }

    pub(super) fn open_inbox_gallery(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.inbox.thread else {
            return;
        };
        let chosen = open
            .chosen
            .and_then(|index| open.messages.get(index))
            .map(|message| message.id);
        let selected = chosen.and_then(|id| pictures(open).find(|(key, _)| key.message == id));
        if let Some((key, _)) = selected.or_else(|| pictures(open).next_back()) {
            self.show_inbox_photo(key, cx);
        }
    }

    fn show_inbox_photo(&mut self, key: Key, cx: &mut Context<Self>) {
        if self.inbox.sending.is_some() {
            return;
        }
        let (Some(open), Some(core), Some(me)) =
            (&mut self.inbox.thread, &self.inbox.core, self.inbox.me)
        else {
            return;
        };
        let Some(media) =
            pictures(open).find_map(|(entry, media)| (entry == key).then(|| media.clone()))
        else {
            return;
        };
        let job = core.fetch_photo(me, media);
        let request = Arc::new(());
        let owner = request.clone();
        let load = cx.spawn(async move |this, cx| {
            let loaded = match job.await {
                Ok(photo) => {
                    cx.background_spawn(async move {
                        let image = decode(&photo, false).ok_or(Error::Invalid)?;
                        Ok((photo, image))
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |view, cx| {
                let Some(gallery) = view
                    .inbox
                    .thread
                    .as_mut()
                    .and_then(|open| open.photos.gallery.as_mut())
                    .filter(|gallery| Arc::ptr_eq(&gallery.request, &owner))
                else {
                    return;
                };
                match loaded {
                    Ok((photo, image)) => {
                        gallery.loaded = Some(Local {
                            photo,
                            preview: image_entity(image, cx),
                        })
                    }
                    Err(Error::SignedOut) => view.inbox_failed(Error::SignedOut, cx),
                    Err(_) => gallery.error = "Photo unavailable. Reopen it to try again.",
                }
                cx.notify();
            });
        });
        open.photos.gallery = Some(Gallery {
            key,
            request,
            _load: load,
            loaded: None,
            error: "",
            saving: false,
        });
        cx.notify();
    }

    pub(super) fn move_inbox_gallery(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(open) = &self.inbox.thread else {
            return;
        };
        let Some(gallery) = &open.photos.gallery else {
            return;
        };
        let key = {
            let mut files = pictures(open).map(|(key, _)| key);
            if next {
                files
                    .find(|key| *key == gallery.key)
                    .and_then(|_| files.next())
            } else {
                let mut files = files.rev();
                files
                    .find(|key| *key == gallery.key)
                    .and_then(|_| files.next())
            }
        };
        if let Some(key) = key {
            self.show_inbox_photo(key, cx);
        }
    }

    fn save_inbox_photo(&mut self, cx: &mut Context<Self>) {
        let Some(gallery) = self
            .inbox
            .thread
            .as_mut()
            .and_then(|open| open.photos.gallery.as_mut())
        else {
            return;
        };
        let Some(photo) = gallery.loaded.as_ref().map(|loaded| loaded.photo.clone()) else {
            return;
        };
        if gallery.saving {
            return;
        }
        let Some(dir) = dirs::download_dir()
            .filter(|path| path.is_dir())
            .or_else(dirs::home_dir)
        else {
            return;
        };
        let name = format!(
            "invid-photo-{}-{}.{}",
            gallery.key.message,
            gallery.key.index + 1,
            photo.kind().extension()
        );
        let dialog = cx.prompt_for_new_path(&dir, Some(&name));
        let request = gallery.request.clone();
        gallery.saving = true;
        cx.spawn(async move |this, cx| {
            let response = dialog.await;
            let active = this
                .update(cx, |view, _| {
                    view.inbox
                        .thread
                        .as_ref()
                        .and_then(|open| open.photos.gallery.as_ref())
                        .is_some_and(|gallery| Arc::ptr_eq(&gallery.request, &request))
                })
                .unwrap_or(false);
            if !active {
                return;
            }
            let notice = match response {
                Ok(Ok(Some(path))) => {
                    match cx.background_spawn(async move { photo.save(path) }).await {
                        Ok(()) => "Photo saved.",
                        Err(Error::Rejected) => "Keep the suggested file extension.",
                        Err(_) => "Could not save the photo. Choose a new file name.",
                    }
                }
                Ok(Ok(None)) => "",
                _ => "The save dialog could not open.",
            };
            let _ = this.update(cx, |view, cx| {
                if let Some(gallery) = view
                    .inbox
                    .thread
                    .as_mut()
                    .and_then(|open| open.photos.gallery.as_mut())
                    .filter(|gallery| Arc::ptr_eq(&gallery.request, &request))
                {
                    gallery.saving = false;
                    gallery.error = notice;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn inbox_gallery(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(open) = &self.inbox.thread else {
            return div();
        };
        let Some(gallery) = &open.photos.gallery else {
            return div();
        };
        let before = pictures(open)
            .next()
            .is_some_and(|(key, _)| key != gallery.key);
        let after = pictures(open)
            .next_back()
            .is_some_and(|(key, _)| key != gallery.key);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .id("close-inbox-gallery")
                            .cursor_pointer()
                            .child("Close · Esc")
                            .keyboard_button()
                            .aria_label("Close photo gallery")
                            .on_click(cx.listener(|v, _, _, cx| v.close_inbox_gallery(cx))),
                    )
                    .when(before, |d| {
                        d.child(
                            div()
                                .id("previous-inbox-photo")
                                .cursor_pointer()
                                .child("Previous")
                                .keyboard_button()
                                .aria_label("Previous photo")
                                .on_click(
                                    cx.listener(|v, _, _, cx| v.move_inbox_gallery(false, cx)),
                                ),
                        )
                    })
                    .when(after, |d| {
                        d.child(
                            div()
                                .id("next-inbox-photo")
                                .cursor_pointer()
                                .child("Next")
                                .keyboard_button()
                                .aria_label("Next photo")
                                .on_click(
                                    cx.listener(|v, _, _, cx| v.move_inbox_gallery(true, cx)),
                                ),
                        )
                    })
                    .when(gallery.loaded.is_some() && !gallery.saving, |d| {
                        d.child(
                            div()
                                .id("save-inbox-photo")
                                .cursor_pointer()
                                .child("Save photo…")
                                .keyboard_button()
                                .aria_label("Save photo")
                                .on_click(cx.listener(|v, _, _, cx| v.save_inbox_photo(cx))),
                        )
                    }),
            )
            .when(!gallery.error.is_empty(), |d| d.child(gallery.error))
            .when(gallery.loaded.is_none() && gallery.error.is_empty(), |d| {
                d.child("Loading photo…")
            })
            .when_some(gallery.loaded.as_ref(), |d, loaded| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .bg(rgb(0x0b0b0c))
                        .overflow_hidden()
                        .child(
                            img(loaded.preview.read(cx).clone())
                                .id(("inbox-gallery-image", loaded.preview.entity_id()))
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                )
            })
    }

    pub(super) fn close_inbox_gallery(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.inbox.thread {
            open.photos.gallery = None;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Rgba, codecs::gif::GifEncoder};

    #[test]
    fn gif_previews_are_static_and_the_gallery_retains_animation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("animation.gif");
        let frames = [(255, 0), (0, 255)].map(|(red, blue)| {
            let image = RgbaImage::from_pixel(4, 2, Rgba([red, 0, blue, 255]));
            Frame::from_parts(image, 0, 0, Delay::from_numer_denom_ms(100, 1))
        });
        GifEncoder::new(std::fs::File::create(&path).unwrap())
            .encode_frames(frames)
            .unwrap();
        let photo = Photo::read(&path).unwrap();
        assert_eq!(decode(&photo, true).unwrap().frame_count(), 1);
        let animated = decode(&photo, false).unwrap();
        assert_eq!(animated.frame_count(), 2);
        assert_eq!(animated.delay(0).numer_denom_ms(), (100, 1));
        assert_eq!(&animated.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        assert_eq!(&animated.as_bytes(1).unwrap()[..4], &[255, 0, 0, 255]);

        std::fs::write(&path, b"GIF89a\x08\x00").unwrap();
        let truncated = Photo::read(&path).unwrap();
        assert!(decode(&truncated, false).is_none());
    }

    #[test]
    fn retries_keep_the_message_id_until_the_draft_changes() {
        let mut attachments = Attachments::default();
        let (original, _) = attachments.outgoing("hello", None);
        let (retry, _) = attachments.outgoing("hello", None);
        assert_eq!(original, retry);
        let (edited, _) = attachments.outgoing("hello", Some(5));
        assert_ne!(original, edited);
    }
}
