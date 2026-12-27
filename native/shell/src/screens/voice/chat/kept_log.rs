//! The Server log kept on this computer (`invid_core::moderation::Keep`), as
//! the Server log panel shows it: the lines saved in earlier connections
//! above this one's, with a heading for each day.
use super::Chat;
use crate::ui::{Toast, confirm::Confirm, toast};
use gpui::{App, Context, ListAlignment, ListState, SharedString, Task};
use invid_core::{
    local_time,
    moderation::{Keep, LogEntry, LogKind, SavedLine},
};
use std::rc::Rc;

/// A row of the panel.
#[derive(Clone, Debug, PartialEq)]
pub enum LogRow {
    Day(SharedString),
    /// Between what earlier connections left and this one.
    Now,
    Line(LogEntry),
}

/// What the rows were last worked out from.
#[derive(Clone, PartialEq)]
struct Shape {
    source: u64,
    /// The number and time of the newest line: "Reconnecting (attempt 2)"
    /// keeps its number.
    newest: Option<(u64, u64)>,
    saved: *const Vec<SavedLine>,
    hidden: Vec<LogKind>,
    cleared: (u64, bool),
    today: String,
}

pub struct KeptLog {
    saved: Rc<Vec<SavedLine>>,
    /// What `saved` was read for: the log's source, how often saved lines
    /// had been deleted, and the choice.
    read_for: Option<(u64, u64, Keep)>,
    /// The newest line of this connection when it was read.
    covered: u64,
    reading: Option<Task<()>>,
    /// Clear the log hid the earlier lines too, until the next connection.
    pub(super) hidden: bool,
    /// Clear saved log asks first.
    pub(super) asking: bool,
    shape: Option<Shape>,
    rows: Rc<Vec<LogRow>>,
    pub list: ListState,
}

impl Default for KeptLog {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, gpui::px(400.));
        list.set_follow_mode(gpui::FollowMode::Tail);
        Self {
            saved: Default::default(),
            read_for: None,
            covered: 0,
            reading: None,
            hidden: false,
            asking: false,
            shape: None,
            rows: Default::default(),
            list,
        }
    }
}

impl Chat {
    /// Reads the saved lines while the panel is open: for a connection, when
    /// some were deleted, and when this connection's oldest lines have gone
    /// from memory (the core keeps its latest 200) since they were read.
    pub(super) fn read_kept_log(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let (Some(profile), Some(view)) = (session.profile().cloned(), session.connected_view())
        else {
            return;
        };
        let keep = profile.server_log_keep();
        if !keep.saves() {
            if !self.kept_log.saved.is_empty() {
                self.kept_log.saved = Default::default();
            }
            self.kept_log.reading = None;
            self.kept_log.read_for = None;
            return;
        }
        let log = &view.board.log;
        let read_for = (log.source, profile.server_log_changes(), keep);
        let kept = &self.kept_log;
        let missing = (log.entries.front()).is_some_and(|e| e.seq > kept.covered + 1);
        if kept.read_for == Some(read_for) && !missing {
            return;
        }
        let covered = log.entries.back().map_or(0, |e| e.seq);
        let lines = profile.saved_server_log(&view.community.server.id, view.board.standing.me);
        let reading = cx.spawn(async move |this, cx| {
            // Not readable (a locked keyring): this connection's are shown.
            let lines = lines.await.unwrap_or_default();
            let _ = this.update(cx, |chat, cx| {
                chat.kept_log.saved = Rc::new(lines);
                chat.kept_log.reading = None;
                cx.notify();
            });
        });
        let kept = &mut self.kept_log;
        if kept.read_for.is_some_and(|r| r.0 != log.source) {
            // Another server's, perhaps.
            kept.saved = Default::default();
        }
        (kept.read_for, kept.covered) = (Some(read_for), covered);
        kept.reading = Some(reading);
    }

    /// The panel's rows, oldest first; its list is told what changed.
    pub(in super::super) fn log_rows(
        &mut self,
        log: &invid_core::moderation::ServerLog,
    ) -> Rc<Vec<LogRow>> {
        let shape = Shape {
            source: log.source,
            newest: log.entries.back().map(|e| (e.seq, e.at)),
            saved: Rc::as_ptr(&self.kept_log.saved),
            hidden: self.log_prefs.hidden.clone(),
            cleared: (self.log_cleared, self.kept_log.hidden),
            today: local_time::date_time((super::super::session::now_ms() / 1000) as i64)
                .rsplit_once(", ")
                .map(|(day, _)| day.to_owned())
                .unwrap_or_default(),
        };
        if self.kept_log.shape.as_ref() == Some(&shape) {
            return self.kept_log.rows.clone();
        }
        let first = log.entries.front().map_or(u64::MAX, |e| e.seq);
        let earlier: Vec<&LogEntry> = (self.kept_log.saved.iter())
            .filter(|l| !l.current && !self.kept_log.hidden && self.log_prefs.shows(l.entry.kind))
            .map(|l| &l.entry)
            .collect();
        // Those of this connection gone from memory, then those in it.
        let now: Vec<&LogEntry> = (self.kept_log.saved.iter())
            .filter(|l| l.current && l.entry.seq < first)
            .map(|l| &l.entry)
            .chain(log.entries.iter())
            .filter(|e| self.log_shows(e))
            .collect();
        let rows = Rc::new(rows(&earlier, &now));
        let kept = &mut self.kept_log;
        let old = &kept.rows;
        // Only what differs is measured again, so the place read stays.
        let start = (old.iter().zip(rows.iter()))
            .take_while(|(a, b)| a == b)
            .count();
        let end = (old[start..].iter().rev())
            .zip(rows[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        kept.list
            .splice(start..old.len() - end, rows.len() - start - end);
        kept.rows = rows.clone();
        kept.shape = Some(shape);
        rows
    }

    /// Whether the log is being kept on this computer.
    pub(in super::super) fn log_is_kept(&self, cx: &App) -> bool {
        (self.session.read(cx).profile()).map_or(!self.kept_log.saved.is_empty(), |p| {
            p.server_log_keep().saves()
        })
    }

    pub(in super::super) fn ask_to_clear_kept_log(&mut self, cx: &mut Context<Self>) {
        self.log_menu = false;
        self.kept_log.asking = true;
        cx.notify();
    }

    /// "Delete the saved log?", over the window.
    pub(super) fn kept_log_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<crate::ui::ConfirmDialog> {
        if !self.kept_log.asking {
            return None;
        }
        let server = (self.session.read(cx).connected_view())
            .map(|v| v.community.server.name.clone())
            .unwrap_or_default();
        let (close, run) = (cx.weak_entity(), cx.weak_entity());
        Some(crate::ui::ConfirmDialog::new(
            "vlog-clear-saved-confirm",
            Confirm {
                title: "Clear saved log?".into(),
                body: format!("The Server log saved for {server} is deleted from this computer. You can't undo this. What happens from now on is still saved.").into(),
                label: "Clear saved log".into(),
            },
            move |_, cx| {
                let _ = close.update(cx, |c, cx| {
                    c.kept_log.asking = false;
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = run.update(cx, |c, cx| c.clear_kept_log(cx));
            },
        ))
    }

    fn clear_kept_log(&mut self, cx: &mut Context<Self>) {
        self.kept_log.asking = false;
        self.clear_log(cx);
        let session = self.session.read(cx);
        let (Some(profile), Some(view)) = (session.profile(), session.connected_view()) else {
            self.kept_log.saved = Default::default();
            return;
        };
        let cleared =
            profile.clear_saved_server_log(&view.community.server.id, view.board.standing.me);
        cx.spawn(async move |_, cx| {
            if let Err(kind) = cleared.await {
                cx.update(|cx| {
                    let why = crate::debug::io_error(
                        cx,
                        "Something went wrong. Try again.",
                        "NativeProfile::clear_saved_server_log",
                        &kind.into(),
                    );
                    toast::show(Toast::danger("Couldn't clear the saved log", why), cx);
                });
            }
        })
        .detach();
    }

    /// Lines as if saved before, for the preview and tests.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_kept_log(&mut self, lines: Vec<SavedLine>, cx: &mut Context<Self>) {
        self.kept_log.saved = Rc::new(lines);
        cx.notify();
    }
}

/// With nothing from earlier the panel looks as it does without saving:
/// this connection's lines alone.
fn rows(earlier: &[&LogEntry], now: &[&LogEntry]) -> Vec<LogRow> {
    if earlier.is_empty() {
        return now.iter().map(|e| LogRow::Line((*e).clone())).collect();
    }
    let all = || earlier.iter().chain(now);
    let seconds = |e: &LogEntry| (e.at / 1000) as i64;
    let new_day = local_time::new_days(all().map(|e| seconds(e)));
    let mut rows = Vec::with_capacity(new_day.len() + 16);
    for (ix, (entry, new_day)) in all().zip(new_day).enumerate() {
        if ix == earlier.len() {
            rows.push(LogRow::Now);
        }
        if new_day {
            rows.push(LogRow::Day(
                local_time::day_label_year(seconds(entry)).into(),
            ));
        }
        rows.push(LogRow::Line((*entry).clone()));
    }
    if now.is_empty() {
        rows.push(LogRow::Now);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::super::tests::open;
    use super::*;
    use gpui::{Entity, TestAppContext, VisualTestContext};

    const DAY: u64 = 86_400_000;

    fn line(seq: u64, at: u64, text: &str) -> LogEntry {
        LogEntry {
            seq,
            at,
            kind: LogKind::Moves,
            icon: "swap_horiz",
            who: None,
            text: text.into(),
        }
    }

    fn words(rows: &[LogRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                LogRow::Day(_) => "(day)".into(),
                LogRow::Now => "(now)".into(),
                LogRow::Line(e) => e.text.clone(),
            })
            .collect()
    }

    fn shown(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<String> {
        chat.update(cx, |c, cx| {
            let log = c
                .session
                .read(cx)
                .connected_view()
                .unwrap()
                .board
                .log
                .clone();
            let rows = c.log_rows(&log);
            assert_eq!(c.kept_log.list.item_count(), rows.len());
            words(&rows)
        })
    }

    #[test]
    fn earlier_lines_come_first_under_their_days() {
        let at = 1_797_407_280_000;
        let lines = [
            line(1, at - 9 * DAY, "a"),
            line(2, at - 9 * DAY + 1, "b"),
            line(1, at - DAY, "c"),
            line(1, at, "d"),
        ];
        let [a, b, c, d] = lines.each_ref();
        assert_eq!(
            words(&rows(&[a, b, c], &[d])),
            ["(day)", "a", "b", "(day)", "c", "(now)", "(day)", "d"]
        );
        assert_eq!(words(&rows(&[], &[c, d])), ["c", "d"]);
        assert_eq!(words(&rows(&[a], &[])), ["(day)", "a", "(now)"]);
    }

    #[gpui::test]
    fn the_panel_joins_what_was_saved_with_what_is_in_memory(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let at = 1_797_407_280_000;
        let live = |chat: &Entity<Chat>,
                    seqs: std::ops::RangeInclusive<u64>,
                    cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.session.update(cx, |s, _| {
                    let view = s.live_mut().unwrap().view.as_mut().unwrap();
                    view.board.log.entries = std::sync::Arc::new(
                        seqs.map(|n| line(n, at, &format!("now {n}"))).collect(),
                    );
                })
            })
        };
        live(&chat, 3..=4, cx);
        assert_eq!(shown(&chat, cx), ["now 3", "now 4"]);
        chat.update(cx, |c, cx| {
            let saved = |current, entry| SavedLine { entry, current };
            let lines = vec![
                saved(false, line(1, at, "before")),
                // Gone from memory since; the third is in both.
                saved(true, line(1, at, "now 1")),
                saved(true, line(2, at, "now 2")),
                saved(true, line(3, at, "now 3")),
            ];
            c.fixture_kept_log(lines, cx);
        });
        let all = [
            "(day)", "before", "(now)", "now 1", "now 2", "now 3", "now 4",
        ];
        assert_eq!(shown(&chat, cx), all);
        live(&chat, 3..=5, cx);
        assert_eq!(shown(&chat, cx).last().unwrap(), "now 5");
        // Filters hold for both.
        chat.update(cx, |c, _| c.log_prefs.hidden = vec![LogKind::Moves]);
        assert!(shown(&chat, cx).is_empty());
        chat.update(cx, |c, _| c.log_prefs.hidden.clear());
        // Clear the log hides what is listed until the next connection.
        chat.update(cx, |c, cx| c.clear_log(cx));
        assert!(shown(&chat, cx).is_empty());
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                view.board.log.source += 1;
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(shown(&chat, cx)[..2], ["(day)", "before"]);
        // Clear saved log leaves nothing of it.
        chat.update(cx, |c, cx| c.clear_kept_log(cx));
        assert!(shown(&chat, cx).is_empty());
    }

    /// With a real profile, sealed files and all: what an earlier run saved
    /// is read when the panel opens, and goes as the settings say.
    #[gpui::test]
    #[ignore = "needs a disposable keyring (scripts/test-native-desktop.sh)"]
    fn an_earlier_runs_log_is_read_from_the_profile(cx: &mut TestAppContext) {
        use super::super::super::screen::Panel;
        use invid_core::{migration::NativeProfile, moderation::ServerLog};
        assert_eq!(
            std::env::var("INVID_TEST_PROTECTED").as_deref(),
            Ok("1"),
            "Run only in a disposable keyring session"
        );
        cx.executor().allow_parking();
        let (chat, cx) = open(cx);
        let (server, me, now) = chat.read_with(cx, |c, cx| {
            let view = c.session.read(cx).connected_view().unwrap();
            let now = view.board.log.entries.len();
            (
                view.community.server.id.clone(),
                view.board.standing.me,
                now,
            )
        });
        let at = super::super::super::session::now_ms();
        let before = ServerLog {
            source: 77,
            entries: std::sync::Arc::new(
                [line(1, at - 10 * DAY, "old"), line(2, at - DAY, "lately")].into(),
            ),
        };
        let folder = tempfile::tempdir().unwrap();
        let profile = NativeProfile::fixture_with_server_log(
            folder.path(),
            Keep::AllTime,
            &server,
            me,
            &before,
        )
        .unwrap();
        let profile = std::sync::Arc::new(profile);
        let given = profile.clone();
        let session = chat.read_with(cx, |c, _| c.session.clone());
        session.update(cx, |s, _| s.set_profile_for_test(given));
        chat.update(cx, |c, cx| c.open_panel(Panel::Log, cx));
        // The file is read on a thread of the core's.
        let wait = |want: usize, cx: &mut VisualTestContext| {
            for _ in 0..200 {
                cx.run_until_parked();
                let lines = shown(&chat, cx)
                    .iter()
                    .filter(|w| !w.starts_with('('))
                    .count();
                if lines == want {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
                session.update(cx, |_, cx| cx.notify());
            }
            panic!("wanted {want} lines, has {:?}", shown(&chat, cx));
        };
        wait(now + 2, cx);
        assert_eq!(shown(&chat, cx)[..4], ["(day)", "old", "(day)", "lately"]);
        assert!(chat.read_with(cx, |c, cx| c.log_is_kept(cx)));
        // A shorter time takes the older line off the open panel.
        drop(profile.set_server_log_keep(Keep::Days7).unwrap());
        wait(now + 1, cx);
        assert_eq!(shown(&chat, cx)[1], "lately");
        // Saving nothing leaves this connection's alone.
        drop(profile.set_server_log_keep(Keep::OnConnection).unwrap());
        wait(now, cx);
        assert!(!chat.read_with(cx, |c, cx| c.log_is_kept(cx)));
        assert!(!folder.path().join("native-server-logs-v1").exists());
    }
}
