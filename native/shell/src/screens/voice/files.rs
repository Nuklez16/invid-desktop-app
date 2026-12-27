//! A channel's files (`FilesDialog.tsx`): the list, uploads and downloads.
//! Uploads still going when it closes are cancelled.
use super::{model, screen::VoiceScreen, session::VoiceSession};
use crate::{
    theme,
    ui::{Button, Dialog, EmptyState, Icon, IconButton, toast},
};
use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use invid_core::{
    file_list,
    sidebar::{ChannelFile, FileLimit, FileTransfer},
    voice::Command,
};
use std::{path::PathBuf, time::Duration};

/// Uploads that go at the same time; the rest wait their turn.
pub const AT_ONCE: usize = 2;

/// How long a finished upload stays as "Uploaded" before the list shows it.
const LINGER: Duration = Duration::from_secs(2);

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
    /// Its turn has come (at most `AT_ONCE` go at a time).
    pub started: bool,
    /// The server has it.
    pub finished: bool,
}

/// Where an upload is, for its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Waiting,
    Going,
    /// Every byte is sent; the server's receipt has not come.
    Finishing,
    Uploaded,
    Failed,
}

impl Upload {
    pub fn phase(&self) -> Phase {
        if self.failure.is_some() {
            Phase::Failed
        } else if self.finished {
            Phase::Uploaded
        } else if !self.started {
            Phase::Waiting
        } else if self.done >= 1. {
            Phase::Finishing
        } else {
            Phase::Going
        }
    }

    /// The line under the name for the phase, if it has no bar of its own.
    pub fn line(&self) -> String {
        match self.phase() {
            Phase::Waiting => format!("Waiting… · {}", model::format_bytes(self.size)),
            Phase::Going => progress_line(self.done, self.size),
            Phase::Finishing => format!("Finishing… · {}", model::format_bytes(self.size)),
            Phase::Uploaded => format!("Uploaded · {}", model::format_bytes(self.size)),
            Phase::Failed => self
                .failure
                .as_ref()
                .map(|f| f.line.clone())
                .unwrap_or_default(),
        }
    }
}

/// The block's header: "Uploading 2 files" while any are going or waiting,
/// "Uploaded" when the rest are done.
pub fn uploads_header(uploads: &[Upload]) -> Option<String> {
    let active = uploads
        .iter()
        .filter(|u| matches!(u.phase(), Phase::Waiting | Phase::Going | Phase::Finishing))
        .count();
    if active > 0 {
        Some(format!(
            "Uploading {active} {}",
            if active == 1 { "file" } else { "files" }
        ))
    } else if uploads.iter().any(|u| u.phase() == Phase::Uploaded) {
        Some("Uploaded".into())
    } else {
        None
    }
}

/// Uploads that may start now, in order, given how many are going.
pub fn next_starts(uploads: &[Upload]) -> Vec<u64> {
    let going = uploads
        .iter()
        .filter(|u| matches!(u.phase(), Phase::Going | Phase::Finishing))
        .count();
    uploads
        .iter()
        .filter(|u| u.phase() == Phase::Waiting)
        .map(|u| u.key)
        .take(AT_ONCE.saturating_sub(going))
        .collect()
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

/// The name to show for a file.
fn label(file: &ChannelFile) -> String {
    if !file.display.is_empty() {
        file.display.clone()
    } else if file.meta.is_null() {
        file.name.clone()
    } else {
        file_list::SEALED_NAME.into()
    }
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
    /// Adds an upload to the list, or shows why the file cannot go up. It
    /// starts when fewer than `AT_ONCE` are going.
    pub(super) fn start_upload(&mut self, mut upload: Upload, cx: &mut Context<Self>) {
        upload.failure = None;
        upload.done = 0.;
        upload.started = false;
        upload.finished = false;
        let limit = self.file_limit(cx);
        self.upload_tasks.remove(&upload.key);
        match self.uploads.iter_mut().find(|u| u.key == upload.key) {
            Some(row) => *row = upload.clone(),
            None => self.uploads.push(upload.clone()),
        }
        if let Some(limit) = &limit
            && let Some(failure) = refusal(upload.size, limit)
            && let Some(row) = self.uploads.iter_mut().find(|u| u.key == upload.key)
        {
            row.failure = Some(failure);
        }
        self.pump_uploads(cx);
        cx.notify();
    }

    fn file_limit(&self, cx: &Context<Self>) -> Option<FileLimit> {
        let view = self.session.read(cx).connected_view()?;
        view.voice
            .files
            .as_ref()?
            .files
            .as_ref()
            .map(|f| f.limit.clone())
    }

    /// Starts the waiting uploads whose turn has come.
    fn pump_uploads(&mut self, cx: &mut Context<Self>) {
        for key in next_starts(&self.uploads) {
            if let Some(row) = self.uploads.iter_mut().find(|u| u.key == key) {
                row.started = true;
            }
            self.run_upload(key, cx);
        }
    }

    fn run_upload(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(upload) = self.uploads.iter().find(|u| u.key == key).cloned() else {
            return;
        };
        let max_bytes = self
            .file_limit(cx)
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
                    Ok(()) => this.upload_done(key, cx),
                    Err(message) => {
                        if let Some(row) = this.uploads.iter_mut().find(|u| u.key == key) {
                            row.failure = Some(describe(&message, row.size));
                        }
                        cue(&this.session, "file_failed", cx);
                    }
                }
                this.pump_uploads(cx);
                cx.notify();
            });
        });
        self.upload_tasks.insert(key, task);
    }

    /// The server has the file: the row says so for a moment, then the
    /// refreshed list shows the file.
    fn upload_done(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(row) = self.uploads.iter_mut().find(|u| u.key == key) else {
            return;
        };
        row.finished = true;
        row.done = 1.;
        let (channel, name) = (row.channel.clone(), row.name.clone());
        cue(&self.session, "file_done", cx);
        toast::show(
            toast::Toast::done(format!("Uploaded {name}"), "It's in this channel's files."),
            cx,
        );
        self.session
            .read(cx)
            .send(Command::WatchFiles(Some(channel)));
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LINGER).await;
            let _ = this.update(cx, |this, cx| {
                this.upload_tasks.remove(&key);
                this.uploads.retain(|u| u.key != key);
                cx.notify();
            });
        });
        self.upload_tasks.insert(key, task);
    }

    /// Stops an upload; a cancelled one just goes.
    fn cancel_upload(&mut self, key: u64, cx: &mut Context<Self>) {
        self.upload_tasks.remove(&key);
        self.uploads.retain(|u| u.key != key);
        self.pump_uploads(cx);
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
        let server = self.session.read(cx).viewed_address();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                // The dialog, and its channel, went with its server.
                if this.session.read(cx).viewed_address() != server {
                    return;
                }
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
                        started: false,
                        finished: false,
                    };
                    this.start_upload(upload, cx);
                }
            });
        })
        .detach();
    }
}

/// A transfer's sound (Files in Voice sounds), unless the connection is
/// settling.
fn cue(session: &gpui::Entity<VoiceSession>, id: &str, cx: &App) {
    let session = session.read(cx);
    session.cue(session.viewed_live(), id);
}

/// Saves a file where the person picks, then says so.
fn download(screen: &VoiceScreen, file: ChannelFile, cx: &mut Context<VoiceScreen>) {
    let Some(dir) = dirs::download_dir()
        .filter(|d| d.is_dir())
        .or_else(dirs::home_dir)
    else {
        return;
    };
    let shown = label(&file);
    let dialog = cx.prompt_for_new_path(&dir, Some(&file_list::save_name(&shown)));
    let session = screen.session.clone();
    let server = session.read(cx).viewed_address();
    cx.spawn(async move |_, cx| {
        let Ok(Ok(Some(path))) = dialog.await else {
            return;
        };
        let name = shown;
        let saved = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let reply = session.update(cx, |s, _| {
            let (command, reply) = Command::transfer_file(FileTransfer::Download { file, path });
            s.send_to(&server, command);
            reply
        });
        let result = reply
            .await
            .unwrap_or_else(|_| Err("The connection closed.".into()));
        cx.update(|cx| {
            cue(
                &session,
                if result.is_ok() {
                    "file_done"
                } else {
                    "file_failed"
                },
                cx,
            );
            match result {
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
            }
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
    // Only this channel's list counts, and it is asked for once per
    // connection; the core keeps it current after that.
    let here = view.voice.files.as_deref().filter(|f| f.channel == channel);
    let listed = here.and_then(|f| f.files.clone());
    let error = here.and_then(|f| f.error);
    let asked = (channel.clone(), view.voice.connection);
    if screen.files_asked.as_ref() != Some(&asked) {
        session.send(Command::WatchFiles(Some(channel.clone())));
        screen.files_asked = Some(asked);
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
    if listed.is_none() && error.is_none() {
        body = body.child(
            div()
                .text_color(theme::TEXT_3)
                .text_size(theme::TEXT_CONTROL)
                .child("Loading files…"),
        );
    }
    if let Some(error) = error {
        let again = channel.clone();
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .child(
                    div()
                        .flex_1()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::DANGER_TEXT)
                        .child(if listed.is_some() {
                            format!("Couldn't refresh the list. {error}")
                        } else {
                            format!("Couldn't load files. {error}")
                        }),
                )
                .child(
                    Button::new("vfiles-retry", "Retry")
                        .ghost()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.session
                                .read(cx)
                                .send(Command::WatchFiles(Some(again.clone())));
                        })),
                ),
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
        if let Some(header) = uploads_header(&uploads) {
            list = list.child(
                div()
                    .px(theme::sp(10.))
                    .text_size(theme::sp(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::TEXT_3)
                    .child(header),
            );
        }
        for (i, up) in uploads.iter().enumerate() {
            let phase = up.phase();
            let small = match phase {
                Phase::Failed | Phase::Waiting | Phase::Uploaded => div()
                    .truncate()
                    .text_size(theme::sp(12.))
                    .text_color(match phase {
                        Phase::Failed => theme::DANGER_TEXT,
                        _ => theme::TEXT_3,
                    })
                    .child(up.line())
                    .into_any_element(),
                Phase::Going | Phase::Finishing => div()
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
                            .child(up.line()),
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
            let failed = phase == Phase::Failed;
            let uploaded = phase == Phase::Uploaded;
            list = list.child(
                row(("vupload", i))
                    .child(
                        Icon::new(if failed {
                            "error"
                        } else if uploaded {
                            "check_circle"
                        } else {
                            "upload"
                        })
                        .size(theme::sp(20.))
                        .color(if failed {
                            theme::DANGER_TEXT
                        } else if uploaded {
                            theme::ONLINE
                        } else {
                            theme::TEXT_3
                        }),
                    )
                    .child(text(up.name.clone(), small))
                    .children(retry)
                    .when(!uploaded, |d| {
                        d.child(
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
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.cancel_upload(key, cx)),
                            ),
                        )
                    }),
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
                    view.author_name(f.uploader.id, &f.uploader.username)
                ))
                .into_any_element();
            let file = f.clone();
            let gone = f.clone();
            let may_delete = f.uploader.id == me || manage;
            let fname = label(f);
            list = list.child(
                row(("vfile", i))
                    .child(
                        Icon::new("description")
                            .size(theme::sp(20.))
                            .color(theme::TEXT_3),
                    )
                    .child(text(label(f), small))
                    .child(
                        IconButton::new(
                            ("vfile-save", i),
                            "download",
                            format!("Download {}", label(f)),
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
                                                label(&gone)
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

    fn up(key: u64, done: f64, started: bool, finished: bool) -> Upload {
        Upload {
            key,
            channel: "c".into(),
            path: PathBuf::from("a"),
            name: "a".into(),
            size: 1_300,
            done,
            failure: None,
            started,
            finished,
        }
    }

    #[test]
    fn an_upload_goes_waiting_going_finishing_uploaded() {
        assert_eq!(up(1, 0., false, false).phase(), Phase::Waiting);
        assert_eq!(up(1, 0., false, false).line(), "Waiting… · 1.3 KB");
        assert_eq!(up(1, 0.42, true, false).phase(), Phase::Going);
        assert_eq!(up(1, 0.42, true, false).line(), "42% · 546 B of 1.3 KB");
        assert_eq!(up(1, 1., true, false).phase(), Phase::Finishing);
        assert_eq!(up(1, 1., true, false).line(), "Finishing… · 1.3 KB");
        assert_eq!(up(1, 1., true, true).phase(), Phase::Uploaded);
        assert_eq!(up(1, 1., true, true).line(), "Uploaded · 1.3 KB");
        let mut failed = up(1, 0.5, true, false);
        failed.failure = Some(describe("Refused", 1_300));
        assert_eq!(failed.phase(), Phase::Failed);
        assert_eq!(failed.line(), "Upload failed · Refused");
    }

    #[test]
    fn the_header_counts_what_is_still_going() {
        assert_eq!(uploads_header(&[]), None);
        assert_eq!(
            uploads_header(&[up(1, 0.2, true, false)]).as_deref(),
            Some("Uploading 1 file")
        );
        assert_eq!(
            uploads_header(&[
                up(1, 0.2, true, false),
                up(2, 0., false, false),
                up(3, 1., true, true)
            ])
            .as_deref(),
            Some("Uploading 2 files")
        );
        assert_eq!(
            uploads_header(&[up(3, 1., true, true)]).as_deref(),
            Some("Uploaded")
        );
    }

    #[test]
    fn two_uploads_go_at_a_time() {
        let all = [
            up(1, 0.3, true, false),
            up(2, 0., false, false),
            up(3, 0., false, false),
        ];
        assert_eq!(next_starts(&all), vec![2]);
        let none = [
            up(1, 0., false, false),
            up(2, 0., false, false),
            up(3, 0., false, false),
        ];
        assert_eq!(next_starts(&none), vec![1, 2]);
        // A finished row does not hold a place.
        let done = [
            up(1, 1., true, true),
            up(2, 1., true, false),
            up(3, 0., false, false),
        ];
        assert_eq!(next_starts(&done), vec![3]);
    }

    #[test]
    fn a_file_shows_its_real_name() {
        let mut f = ChannelFile {
            id: "1".into(),
            channel_id: "c".into(),
            name: "file".into(),
            size: 10,
            uploader: invid_core::sidebar::FileUploader {
                id: 1,
                username: "a".into(),
            },
            meta: serde_json::json!({"epoch": 1}),
            created_at: 0,
            display: String::new(),
        };
        assert_eq!(label(&f), "Encrypted file", "never the stored `file`");
        f.display = "plan.pdf".into();
        assert_eq!(label(&f), "plan.pdf");
        f.display.clear();
        f.meta = serde_json::Value::Null;
        f.name = "old.txt".into();
        assert_eq!(label(&f), "old.txt");
    }
}
