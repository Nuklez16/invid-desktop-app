use super::ServerList;
use crate::focus::KeyboardButton as _;
use gpui::{
    Context, IntoElement, ParentElement, Styled, UniformListScrollHandle, div, prelude::*, px, rgb,
    uniform_list,
};
use invid_core::moderation::{LogEntry, LogKind, LogPreferences, ServerLog};
use std::collections::VecDeque;

const VIEW_ROWS: usize = 6;

#[derive(Default)]
pub(super) struct LogView {
    pub(super) open: bool,
    prefs: Option<LogPreferences>,
    latest: u64,
    seen: u64,
    source: u64,
    entries: VecDeque<LogEntry>,
    scroll: UniformListScrollHandle,
    displayed: u64,
    warning: bool,
}

impl LogView {
    pub(super) fn sync(&mut self, log: &ServerLog) {
        if log.source == 0 {
            return;
        }
        if self.source != log.source {
            self.source = log.source;
            self.latest = 0;
            self.seen = 0;
            self.entries.clear();
            self.displayed = 0;
        }
        let mut fresh = log
            .entries
            .iter()
            .filter(|entry| entry.seq > self.latest)
            .peekable();
        if fresh.peek().is_none() {
            return;
        }
        if self.prefs.as_ref().is_none_or(|prefs| !prefs.muted) {
            self.entries.extend(fresh.cloned());
            let excess = self.entries.len().saturating_sub(200);
            self.entries.drain(..excess);
        }
        if let Some(last) = log.entries.back() {
            self.latest = last.seq;
        }
    }

    fn seen(&mut self) {
        self.seen = self.latest;
    }

    fn unread(&self, prefs: &LogPreferences) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.seq > self.seen && prefs.shows(entry.kind))
            .count()
    }

    fn open(&mut self) {
        self.open = true;
        self.scroll = Default::default();
        self.displayed = 0;
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.seen();
    }
}

fn event_line(entry: &LogEntry) -> String {
    let seconds = entry.at / 1000 % 86400;
    format!(
        "{:02}:{:02}:{:02}  {}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        entry.text
    )
}

impl ServerList {
    pub(super) fn toggle_server_log(&mut self, cx: &mut Context<Self>) {
        if self.people.log.open {
            self.people.log.open = false;
        } else {
            self.people.log.open();
        }
        cx.notify();
    }

    fn change_log_preferences(&mut self, kind: Option<LogKind>, cx: &mut Context<Self>) {
        let Some(prefs) = &mut self.people.log.prefs else {
            return;
        };
        match kind {
            Some(kind) if prefs.shows(kind) => prefs.hidden.push(kind),
            Some(kind) => prefs.hidden.retain(|hidden| *hidden != kind),
            None => prefs.muted = !prefs.muted,
        }
        self.people.log.warning = self.profile.save_log_preferences(prefs).is_err();
        cx.notify();
    }

    pub(super) fn server_log_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = &mut self.people.log;
        if state.prefs.is_none() {
            let prefs = self.profile.log_preferences();
            if prefs.muted {
                state.clear();
            }
            state.prefs = Some(prefs);
        }
        let prefs = state.prefs.clone().unwrap_or_default();
        let unread = state.unread(&prefs);
        let open = state.open;
        let label = if !open && unread > 0 {
            format!("Server log ({unread} new) · Alt+L")
        } else {
            "Server log · Alt+L".to_owned()
        };
        let mute_label = if prefs.muted {
            "Unmute feed"
        } else {
            "Mute feed"
        };
        let mut contents = div().flex().flex_col().gap_1().child(
            div()
                .id("toggle-server-log")
                .text_sm()
                .cursor_pointer()
                .keyboard_button()
                .aria_label(label.clone())
                .on_click(cx.listener(|v, _, _, cx| v.toggle_server_log(cx)))
                .child(label),
        );
        if !open {
            return contents;
        }
        state.seen();
        let lines: Vec<_> = state
            .entries
            .iter()
            .filter(|entry| prefs.shows(entry.kind))
            .map(|entry| (entry.seq, event_line(entry)))
            .collect();
        let latest = lines.last().map_or(0, |(seq, _)| *seq);
        if latest != state.displayed && state.scroll.is_scrolled_to_end().unwrap_or(true) {
            state.scroll.scroll_to_bottom();
        }
        state.displayed = latest;
        let count = lines.len();
        let no_events = state.entries.is_empty();
        let scroll = state.scroll.clone();
        contents = contents
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .text_sm()
                    .children(LogKind::ALL.into_iter().map(|kind| {
                        div()
                            .id(("server-log-filter", kind as usize))
                            .cursor_pointer()
                            .child(format!(
                                "{} {}",
                                if prefs.shows(kind) { "☑" } else { "☐" },
                                kind.label()
                            ))
                            .keyboard_button()
                            .aria_label(kind.label())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.change_log_preferences(Some(kind), cx)
                            }))
                    }))
                    .child(
                        div()
                            .id("mute-server-log")
                            .cursor_pointer()
                            .child(mute_label)
                            .keyboard_button()
                            .aria_label(mute_label)
                            .on_click(
                                cx.listener(|v, _, _, cx| v.change_log_preferences(None, cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("clear-server-log")
                            .cursor_pointer()
                            .child("Clear log")
                            .keyboard_button()
                            .aria_label("Clear log")
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.people.log.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("close-server-log")
                            .cursor_pointer()
                            .child("Close · Esc")
                            .keyboard_button()
                            .aria_label("Close · Esc")
                            .on_click(cx.listener(|v, _, _, cx| v.toggle_server_log(cx))),
                    ),
            )
            .when(state.warning, |d| {
                d.child(
                    div()
                        .text_sm()
                        .child("Could not save server log preferences."),
                )
            });
        if count == 0 {
            return contents.child(div().text_sm().child(if no_events {
                "No events in this log."
            } else {
                "No events match these filters."
            }));
        }
        contents
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(0xc3c3cb))
                    .child("Time in UTC"),
            )
            .child(
                uniform_list("server-log-entries", count, move |range, _, _| {
                    range
                        .filter_map(|index| lines.get(index))
                        .map(|(seq, text)| {
                            div()
                                .id(("server-log-entry", *seq as usize))
                                .h_7()
                                .px_2()
                                .text_sm()
                                .bg(rgb(0x1a1a1e))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(text.clone())
                        })
                        .collect()
                })
                .track_scroll(&scroll)
                .h(px(count.min(VIEW_ROWS) as f32 * 28.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn snapshot(source: u64, count: u64) -> ServerLog {
        let entries = (1..=count)
            .map(|seq| LogEntry {
                seq,
                at: 0,
                kind: if seq % 2 == 0 {
                    LogKind::Files
                } else {
                    LogKind::People
                },
                text: format!("event {seq}"),
            })
            .collect();
        ServerLog {
            source,
            entries: Arc::new(entries),
        }
    }

    #[test]
    fn log_filters_unread_and_clear_and_mute_do_not_replay_history() {
        let mut log = LogView::default();
        let prefs = LogPreferences {
            hidden: vec![LogKind::Files],
            muted: false,
        };
        log.sync(&snapshot(1, 4));
        assert_eq!(log.unread(&prefs), 2);
        log.seen();
        assert_eq!(log.unread(&prefs), 0);
        log.clear();
        log.sync(&snapshot(1, 5));
        assert_eq!(log.entries.len(), 1);
        let mut muted = prefs.clone();
        muted.muted = true;
        log.prefs = Some(muted);
        log.sync(&snapshot(1, 7));
        log.prefs = Some(prefs.clone());
        log.sync(&snapshot(1, 9));
        assert_eq!(
            log.entries
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<_>>(),
            [5, 8, 9]
        );
        assert_eq!(log.unread(&prefs), 2);
        log.sync(&snapshot(2, 2));
        assert_eq!(log.entries.len(), 2);
        assert_eq!(log.unread(&prefs), 1);
    }
}
