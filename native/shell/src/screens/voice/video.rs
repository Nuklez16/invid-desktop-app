//! A video attachment: a Save card, as the native app does not play video
//! yet. The card takes the file's details and where its bytes come from, so
//! a player can take its place later without touching the chat.
use super::{model, session::VoiceSession};
use crate::{
    theme,
    ui::{Button, Icon},
};
use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, div,
};
use invid_core::{text::Media, voice::Command};
use std::path::PathBuf;

/// What the card shows about a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDetails {
    pub name: String,
    pub size: u64,
}

/// Where a file's bytes come from.
#[derive(Clone)]
pub enum BytesSource {
    /// Attachment `index` of message `message` in `channel`, over the session.
    Attachment {
        session: Entity<VoiceSession>,
        channel: String,
        message: u64,
        index: usize,
    },
}

impl BytesSource {
    /// The bytes, decrypted and checked by the core.
    pub fn fetch(&self, cx: &App) -> impl Future<Output = Result<Media, String>> + use<> {
        match self {
            Self::Attachment {
                session,
                channel,
                message,
                index,
            } => {
                let (command, reply) = Command::media(channel.clone(), *message, *index);
                session.read(cx).send(command);
                async move {
                    reply
                        .await
                        .unwrap_or_else(|_| Err("The connection closed.".into()))
                }
            }
        }
    }

    /// Writes the bytes to `path`.
    pub fn save_to(&self, path: PathBuf, cx: &App) {
        match self {
            Self::Attachment {
                session,
                channel,
                message,
                index,
            } => session.read(cx).send(Command::SaveAttachment(
                channel.clone(),
                *message,
                *index,
                path,
            )),
        }
    }
}

/// Asks where to save the file, then saves it there.
pub fn save_as(name: &str, source: BytesSource, cx: &mut App) {
    let Some(dir) = dirs::download_dir()
        .filter(|d| d.is_dir())
        .or_else(dirs::home_dir)
    else {
        return;
    };
    let dialog = cx.prompt_for_new_path(&dir, Some(name));
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = dialog.await else {
            return;
        };
        cx.update(|cx| source.save_to(path, cx));
    })
    .detach();
}

/// The video card: the film icon, name, size and Save.
pub fn video_card(
    id: impl Into<SharedString>,
    file: &FileDetails,
    source: BytesSource,
) -> AnyElement {
    let name = file.name.clone();
    div()
        .flex()
        .items_center()
        .gap(theme::sp(10.))
        .w(theme::sp(400.))
        .max_w_full()
        .p(theme::sp(10.))
        .border_1()
        .border_color(theme::BORDER)
        .rounded(theme::RADIUS_PANEL)
        .bg(theme::SURFACE)
        .child(Icon::new("movie").size(theme::sp(24.)).color(theme::TEXT_3))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(theme::TEXT_CONTROL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(file.name.clone()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(model::format_bytes(file.size)),
                ),
        )
        .child(
            Button::new(gpui::ElementId::Name(id.into()), "Save")
                .small()
                .icon("download")
                .on_click(move |_, _, cx| save_as(&name, source.clone(), cx)),
        )
        .into_any_element()
}
