//! A channel's files (`FilesDialog.tsx`): the list, uploads and downloads.
//! Uploads still going when it closes are cancelled.
use super::{model, screen::VoiceScreen};
use crate::{
    theme,
    ui::{Button, Dialog, EmptyState, Icon, IconButton, toast},
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use invid_core::{
    sidebar::{Change, ChannelFile, FileLimit, FileTransfer},
    voice::Command,
};
use std::path::PathBuf;

/// Bytes an encrypted file has beyond the file itself: AES-GCM's tag.
pub const TAG_BYTES: u64 = 16;

/// A size in whole megabytes (MiB), rounded down, as limits are written.
pub fn whole_megabytes(bytes: f64) -> u64 {
    (bytes / 1_048_576.).floor().max(0.) as u64
}

/// Why a file cannot go up before it is sent (`uploadRefusal`): too large
/// is checked before empty.
pub fn refusal(size: u64, limit: &FileLimit) -> Option<Failure> {
    let max = limit.max_bytes.unwrap_or(f64::INFINITY);
    if (size + TAG_BYTES) as f64 > max {
        return Some(Failure {
            line: format!(
                "Too large · the limit is {} MB · {}",
                whole_megabytes(max),
                model::format_bytes(size)
            ),
            retry: false,
        });
    }
    (size == 0).then(|| Failure {
        line: format!(
            "Empty file · nothing to upload · {}",
            model::format_bytes(0)
        ),
        retry: false,
    })
}

/// The red line under a failed upload (`describeUpload`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub line: String,
    /// Whether trying the same file again could work.
    pub retry: bool,
}

/// What the core said when an upload failed.
pub fn describe(message: &str, size: u64) -> Failure {
    let lost = ["connection", "disconnected", "unreachable", "closed"]
        .iter()
        .any(|w| message.to_ascii_lowercase().contains(w));
    if lost {
        Failure {
            line: format!(
                "Upload failed · connection lost · {}",
                model::format_bytes(size)
            ),
            retry: true,
        }
    } else {
        Failure {
            line: format!("Upload failed · {message}"),
            retry: false,
        }
    }
}

/// An upload on the dialog: going, or failed until dismissed or retried.
#[derive(Clone, Debug)]
pub struct Upload {
    pub key: u64,
    pub channel: String,
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    /// How much has gone, 0 to 1.
    pub done: f64,
    pub failure: Option<Failure>,
}

/// An upload's line while it goes: `0% · 0 B of 1.3 KB`.
pub fn progress_line(done: f64, size: u64) -> String {
    let done = done.clamp(0., 1.);
    format!(
        "{}% · {} of {}",
        (done * 100.).round() as u32,
        model::format_bytes((done * size as f64).round() as u64),
        model::format_bytes(size)
    )
}

/// The file's size as written: an encrypted one less its tag.
fn shown_size(file: &ChannelFile) -> u64 {
    if file.meta.is_null() {
        file.size
    } else {
        file.size.saturating_sub(TAG_BYTES)
    }
}

impl VoiceScreen {
    /// Starts an upload, or shows why the file cannot go up.
    pub(super) fn start_upload(&mut self, mut upload: Upload, cx: &mut Context<Self>) {
        upload.failure = None;
        upload.done = 0.;
        let limit = self.session.read(cx).connected_view().and_then(|v| {
            v.voice
                .channel_change
                .as_ref()?
                .files
                .as_ref()
                .map(|f| f.limit.clone())
        });
        match self.uploads.iter_mut().find(|u| u.key == upload.key) {
            Some(row) => *row = upload.clone(),
            None => self.uploads.push(upload.clone()),
        }
        if let Some(limit) = &limit
            && let Some(failure) = refusal(upload.size, limit)
        {
            if let Some(row) = self.uploads.iter_mut().find(|u| u.key == upload.key) {
                row.failure = Some(failure);
            }
            cx.notify();
            return;
        }
        let max_bytes = limit
            .and_then(|l| l.max_bytes)
            .map_or(usize::MAX, |m| m as usize);
        let (progress, mut sent) = invid_core::sidebar::upload_progress();
        let (command, reply) = Command::transfer_file(FileTransfer::Upload {
            channel: upload.channel.clone(),
            path: upload.path.clone(),
            max_bytes,
            progress: Some(progress),
        });
        self.session.read(cx).send(command);
        let key = upload.key;
        let task = cx.spawn(async move |this, cx| {
            let watch = async {
                while sent.changed().await.is_ok() {
                    let (gone, total) = *sent.borrow_and_update();
                    let done = if total == 0 {
                        0.
                    } else {
                        gone as f64 / total as f64
                    };
                    let _ = this.update(cx, |this, cx| {
                        if let Some(row) = this.uploads.iter_mut().find(|u| u.key == key) {
                            row.done = done;
                            cx.notify();
                        }
                    });
                }
                std::future::pending::<()>().await;
            };
            let result = match futures_util::future::select(reply, Box::pin(watch)).await {
                futures_util::future::Either::Left((result, _)) => result,
                futures_util::future::Either::Right(((), _)) => return,
            };
            let result = result.unwrap_or_else(|_| Err("The connection closed.".into()));
            let _ = this.update(cx, |this, cx| {
                this.upload_tasks.remove(&key);
                match result {
                    Ok(()) => {
                        let channel = this
                            .uploads
                            .iter()
                            .find(|u| u.key == key)
                            .map(|u| (u.channel.clone(), u.name.clone()));
                        this.uploads.retain(|u| u.key != key);
                        if let Some((channel, name)) = channel {
                            toast::show(
                                toast::Toast::done(
                                    format!("Uploaded {name}"),
                                    "It's in this channel's files.",
                                ),
                                cx,
                            );
                            super::channels::manage(
                                this.session.read(cx),
                                Change::ListFiles { channel },
                            );
                        }
                    }
                    Err(message) => {
                        if let Some(row) = this.uploads.iter_mut().find(|u| u.key == key) {
                            row.failure = Some(describe(&message, row.size));
                        }
                    }
                }
                cx.notify();
            });
        });
        self.upload_tasks.insert(key, task);
        cx.notify();
    }

    /// Stops an upload; a cancelled one just goes.
    fn cancel_upload(&mut self, key: u64, cx: &mut Context<Self>) {
        self.upload_tasks.remove(&key);
        self.uploads.retain(|u| u.key != key);
        cx.notify();
    }

    /// Asks for files and uploads each.
    fn pick_uploads(&mut self, channel: String, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for path in paths {
                    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    this.next_upload += 1;
                    let upload = Upload {
                        key: this.next_upload,
                        channel: channel.clone(),
                        path,
                        name,
                        size,
                        done: 0.,
                        failure: None,
                    };
                    this.start_upload(upload, cx);
                }
            });
        })
        .detach();
    }
}

/// Saves a file where the person picks, then says so.
fn download(screen: &VoiceScreen, file: ChannelFile, cx: &mut Context<VoiceScreen>) {
    let Some(dir) = dirs::download_dir()
        .filter(|d| d.is_dir())
        .or_else(dirs::home_dir)
    else {
        return;
    };
    let dialog = cx.prompt_for_new_path(&dir, Some(&file.name));
    let session = screen.session.clone();
    cx.spawn(async move |_, cx| {
        let Ok(Ok(Some(path))) = dialog.await else {
            return;
        };
        let name = file.name.clone();
        let saved = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let reply = session.update(cx, |s, _| {
            let (command, reply) = Command::transfer_file(FileTransfer::Download { file, path });
            s.send(command);
            reply
        });
        let result = reply
            .await
            .unwrap_or_else(|_| Err("The connection closed.".into()));
        cx.update(|cx| match result {
            Ok(()) => toast::show(
                toast::Toast::done(
                    format!("Downloaded {name}"),
                    if saved == name {
                        String::new()
                    } else {
                        format!("Saved as {saved}.")
                    },
                ),
                cx,
            ),
            Err(e) => toast::show(
                toast::Toast::danger(format!("Couldn't download {name}"), e),
                cx,
            ),
        });
    })
    .detach();
}

/// The Files dialog.
pub fn render(
    screen: &mut VoiceScreen,
    channel: String,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view().cloned() else {
        return div().into_any_element();
    };
    let name = model::find_channel(&view.channels, &channel)
        .map(|c| c.name.to_owned())
        .unwrap_or_else(|| "channel".into());
    let listed = view.voice.channel_change.clone().and_then(|r| r.files);
    if listed.is_none() {
        super::channels::manage(
            session,
            Change::ListFiles {
                channel: channel.clone(),
            },
        );
    }
    let standing = &view.board.standing;
    let me = standing.me;
    let manage = view.text.can_manage || model::has(standing, "text.manage");
    let enabled = listed.as_ref().is_none_or(|l| l.limit.enabled);
    let timed_out = standing
        .timeout_until
        .is_some_and(|t| t > super::session::now_ms());
    let may_upload = enabled && view.text.can_attach && !timed_out;
    let uploads: Vec<Upload> = screen
        .uploads
        .iter()
        .filter(|u| u.channel == channel)
        .cloned()
        .collect();

    // `.vfiles`: 180px with its 8px padding, which a -8px margin takes back.
    let mut body = div()
        .flex()
        .flex_col()
        .gap(theme::sp(4.))
        .min_h(theme::sp(164.));
    if listed.is_none() {
        body = body.child(
            div()
                .text_color(theme::TEXT_3)
                .text_size(theme::TEXT_CONTROL)
                .child("Loading files…"),
        );
    }
    let row = |id: (&'static str, usize)| {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(theme::sp(10.))
            .min_h(theme::sp(48.))
            .pl(theme::sp(10.))
            .pr(theme::sp(4.))
            .py(theme::sp(4.))
            .rounded(theme::RADIUS_CONTROL)
            .hover(|s| s.bg(theme::RAISED))
    };
    let text = |title: String, small: AnyElement| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_size(theme::sp(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(small)
    };
    if !uploads.is_empty() {
        let mut list = div()
            .id("vfiles-uploads")
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .pb(theme::sp(8.))
            .border_b_1()
            .border_color(theme::BORDER)
            .role(gpui::Role::List)
            .aria_label("Uploads");
        for (i, up) in uploads.iter().enumerate() {
            let small = match &up.failure {
                Some(f) => div()
                    .text_size(theme::sp(12.))
                    .text_color(theme::DANGER_TEXT)
                    .child(f.line.clone())
                    .into_any_element(),
                None => div()
                    .flex()
                    .flex_col()
                    .child(
                        // `.vfile progress`: 4px, 6px above and 4px below.
                        div()
                            .id(("vupload-progress", i))
                            .mt(theme::sp(6.))
                            .mb(theme::sp(4.))
                            .h(theme::sp(4.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(theme::CONTROL_BORDER)
                            .role(gpui::Role::ProgressIndicator)
                            .aria_label(format!("Uploading {}", up.name))
                            .aria_value(format!("{}%", (up.done * 100.).round()))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(up.done.clamp(0., 1.) as f32))
                                    .bg(theme::ACCENT),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::sp(12.))
                            .text_color(theme::TEXT_3)
                            .child(progress_line(up.done, up.size)),
                    )
                    .into_any_element(),
            };
            let key = up.key;
            let retry = up.failure.as_ref().is_some_and(|f| f.retry).then(|| {
                let again = up.clone();
                IconButton::new(
                    ("vupload-retry", i),
                    "refresh",
                    format!("Retry {}", up.name),
                )
                .medium()
                .on_click(cx.listener(move |this, _, _, cx| this.start_upload(again.clone(), cx)))
            });
            let failed = up.failure.is_some();
            list = list.child(
                row(("vupload", i))
                    .child(
                        Icon::new(if failed { "error" } else { "upload" })
                            .size(theme::sp(20.))
                            .color(if failed {
                                theme::DANGER_TEXT
                            } else {
                                theme::TEXT_3
                            }),
                    )
                    .child(text(up.name.clone(), small))
                    .children(retry)
                    .child(
                        IconButton::new(
                            ("vupload-close", i),
                            "close",
                            if failed {
                                format!("Dismiss {}", up.name)
                            } else {
                                format!("Cancel uploading {}", up.name)
                            },
                        )
                        .medium()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cancel_upload(key, cx)
                        })),
                    ),
            );
        }
        body = body.child(list);
    }
    if let Some(l) = &listed {
        if l.files.is_empty() && uploads.is_empty() {
            body = body.child(EmptyState::new(
                "folder_open",
                "No files here yet",
                if enabled {
                    "Upload a file to share it with the server."
                } else {
                    "File transfer is switched off on this server."
                },
            ));
        }
        let mut list = div()
            .id("vfiles-list")
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .role(gpui::Role::List)
            .aria_label("Files");
        for (i, f) in l.files.iter().enumerate() {
            let when = if f.created_at > 0 {
                let at = (f.created_at / 1000) as i64;
                format!(
                    " · {} {}",
                    invid_core::local_time::day_label(at),
                    invid_core::local_time::clock_time(at)
                )
            } else {
                String::new()
            };
            let small = div()
                .text_size(theme::sp(12.))
                .text_color(theme::TEXT_3)
                .child(format!(
                    "{} · {}{when}",
                    model::format_bytes(shown_size(f)),
                    f.uploader.username
                ))
                .into_any_element();
            let file = f.clone();
            let gone = f.clone();
            let may_delete = f.uploader.id == me || manage;
            let fname = f.name.clone();
            list = list.child(
                row(("vfile", i))
                    .child(
                        Icon::new("description")
                            .size(theme::sp(20.))
                            .color(theme::TEXT_3),
                    )
                    .child(text(f.name.clone(), small))
                    .child(
                        IconButton::new(
                            ("vfile-save", i),
                            "download",
                            format!("Download {}", f.name),
                        )
                        .medium()
                        .on_click(
                            cx.listener(move |this, _, _, cx| download(this, file.clone(), cx)),
                        ),
                    )
                    .when(may_delete, |d| {
                        d.child(
                            IconButton::new(
                                ("vfile-delete", i),
                                "delete",
                                format!("Delete {fname}"),
                            )
                            .medium()
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_confirm(
                                        crate::ui::Confirm {
                                            title: "Delete file".into(),
                                            body: format!(
                                                "Delete {} for everyone on the server?",
                                                gone.name
                                            )
                                            .into(),
                                            label: "Delete".into(),
                                        },
                                        super::screen::ConfirmRun::DeleteFile(
                                            gone.channel_id.clone(),
                                            gone.id.clone(),
                                        ),
                                        cx,
                                    )
                                },
                            )),
                        )
                    }),
            );
        }
        body = body.child(list);
    }
    let upload_channel = channel.clone();
    Dialog::new("vfiles", format!("Files in {name}"), dismiss)
        .child(body)
        .when(!enabled, |d| {
            d.footer(
                div()
                    .flex_1()
                    .text_size(theme::sp(12.))
                    .text_color(theme::TEXT_3)
                    .child("File transfer is switched off on this server."),
            )
        })
        .footer(
            Button::new("vfiles-close", "Close")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.close_ask(cx))),
        )
        .footer(
            Button::new("vfiles-upload", "Upload")
                .primary()
                .icon("upload")
                .disabled(!may_upload)
                .on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.pick_uploads(upload_channel.clone(), cx)
                    }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_going_upload_says_its_percent_and_bytes() {
        assert_eq!(progress_line(0., 1_300), "0% · 0 B of 1.3 KB");
        assert_eq!(progress_line(0.5, 2_048), "50% · 1.0 KB of 2.0 KB");
        assert_eq!(progress_line(1.2, 10), "100% · 10 B of 10 B");
    }

    #[test]
    fn upload_lines_follow_1_0_0() {
        let limit = FileLimit {
            max_bytes: Some(1_048_576.),
            enabled: true,
        };
        assert_eq!(
            refusal(2 * 1_048_576, &limit).unwrap().line,
            "Too large · the limit is 1 MB · 2.0 MB"
        );
        assert_eq!(
            refusal(0, &limit).unwrap().line,
            "Empty file · nothing to upload · 0 B"
        );
        assert_eq!(refusal(1_048_576 - 16, &limit), None);
        assert!(refusal(1_048_576 - 15, &limit).is_some(), "the tag counts");
        let lost = describe("The connection closed.", 1300);
        assert!(lost.retry);
        assert_eq!(lost.line, "Upload failed · connection lost · 1.3 KB");
        assert!(!describe("Refused", 3).retry);
    }
}
