//! Polls in a channel's chat, as Discord draws them: a question, answers
//! to pick and a Vote button; once you've voted, or the poll has closed,
//! each answer's share as a bar with its percentage and count, and who
//! chose it. Polls aren't end-to-end encrypted: the server counts them.
use super::*;
use crate::ui::{Dialog, Select, Switch, dialog::dialog_text};
use invid_core::text::{NewPoll, Poll};

/// The durations offered, as Discord words them.
const DURATIONS: [(u32, &str); 7] = [
    (1, "1 hour"),
    (4, "4 hours"),
    (8, "8 hours"),
    (24, "24 hours"),
    (72, "3 days"),
    (168, "1 week"),
    (336, "2 weeks"),
];
const DEFAULT_HOURS: u32 = 24;

/// The Create poll dialog's fields.
pub(super) struct PollForm {
    question: Entity<TextField>,
    answers: Vec<Entity<TextField>>,
    multi: bool,
    hours: u32,
    _subscriptions: Vec<gpui::Subscription>,
}

/// A whole-number share of `total`, as Discord rounds it.
pub(super) fn percent(count: usize, total: usize) -> u32 {
    if total == 0 {
        0
    } else {
        ((count as f64 / total as f64) * 100.).round() as u32
    }
}

/// "23h left", "5m left", "2d left".
pub(super) fn time_left(ends_at: u64, now: u64) -> String {
    let minutes = ends_at.saturating_sub(now).div_ceil(60_000);
    if minutes >= 48 * 60 {
        format!("{}d left", minutes / (24 * 60))
    } else if minutes >= 60 {
        format!("{}h left", minutes / 60)
    } else {
        format!("{}m left", minutes.max(1))
    }
}

/// "1 vote", "12 votes".
fn votes(n: usize) -> String {
    if n == 1 {
        "1 vote".into()
    } else {
        format!("{n} votes")
    }
}

/// What can be posted from the typed fields: a question and at least two
/// answers, each within its length, blanks dropped.
pub(super) fn drafted(
    question: &str,
    answers: &[String],
    multi: bool,
    hours: u32,
) -> Option<NewPoll> {
    let question = question.trim();
    let answers: Vec<String> = answers
        .iter()
        .map(|a| a.trim().to_owned())
        .filter(|a| !a.is_empty())
        .collect();
    (!question.is_empty()
        && question.chars().count() <= Poll::MAX_QUESTION
        && (2..=Poll::MAX_ANSWERS).contains(&answers.len())
        && answers
            .iter()
            .all(|a| a.chars().count() <= Poll::MAX_ANSWER))
    .then(|| NewPoll {
        question: question.to_owned(),
        answers,
        multi,
        hours,
    })
}

fn labelled(label: &'static str, body: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(6.))
        .child(super::super::screen::field_label(label))
        .child(body)
}

impl PollForm {
    fn answer(cx: &mut Context<Chat>) -> Entity<TextField> {
        cx.new(|cx| {
            TextField::new(cx)
                .chrome(crate::ui::FieldChrome::Large)
                .label("Answer")
                .placeholder("Type your answer")
        })
    }

    fn new(cx: &mut Context<Chat>) -> Self {
        let question = cx.new(|cx| {
            TextField::new(cx)
                .chrome(crate::ui::FieldChrome::Large)
                .label("Question")
                .placeholder("What question do you want to ask?")
        });
        let answers = vec![Self::answer(cx), Self::answer(cx)];
        let mut form = Self {
            question,
            answers,
            multi: false,
            hours: DEFAULT_HOURS,
            _subscriptions: Vec::new(),
        };
        form.watch(cx);
        form
    }

    /// Redraws as anything is typed, so Post follows the fields.
    fn watch(&mut self, cx: &mut Context<Chat>) {
        self._subscriptions = std::iter::once(&self.question)
            .chain(&self.answers)
            .map(|f| cx.observe(f, |_, _, cx| cx.notify()))
            .collect();
    }

    fn draft(&self, cx: &App) -> Option<NewPoll> {
        let answers: Vec<String> = self
            .answers
            .iter()
            .map(|a| a.read(cx).value().to_owned())
            .collect();
        drafted(
            self.question.read(cx).value(),
            &answers,
            self.multi,
            self.hours,
        )
    }
}

impl Chat {
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn poll_form_for_test(&self) -> Option<(Entity<TextField>, Vec<Entity<TextField>>)> {
        let f = self.poll_form.as_ref()?;
        Some((f.question.clone(), f.answers.clone()))
    }

    #[cfg(any(test, feature = "preview"))]
    pub(super) fn poll_voters_for_test(
        &mut self,
        title: &str,
        voters: &[u64],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.poll_voters(
            title.to_owned(),
            voters,
            gpui::point(gpui::px(760.), gpui::px(380.)),
            window,
            cx,
        );
    }

    pub(super) fn open_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = PollForm::new(cx);
        let focus = form.question.focus_handle(cx);
        self.poll_form = Some(form);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn close_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_form = None;
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    fn post_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(poll) = self.poll_form.as_ref().and_then(|f| f.draft(cx)) else {
            return;
        };
        let Some(channel) = self.shown.clone() else {
            return;
        };
        self.session.read(cx).send(Command::Poll(channel, poll));
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        self.close_poll(window, cx);
    }

    /// The Create poll dialog, while open.
    pub(super) fn poll_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.poll_form.as_ref()?;
        let mut answers = div().flex().flex_col().gap(theme::sp(8.));
        let removable = form.answers.len() > 2;
        for (i, field) in form.answers.iter().enumerate() {
            answers = answers.child(
                div()
                    .flex()
                    .items_end()
                    .gap(theme::sp(4.))
                    .child(div().flex_1().min_w_0().child(field.clone()))
                    .when(removable, |d| {
                        d.child(
                            IconButton::new(
                                ("vpoll-remove", i),
                                "close",
                                format!("Remove answer {}", i + 1),
                            )
                            .medium()
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(f) = this.poll_form.as_mut()
                                        && f.answers.len() > 2
                                        && i < f.answers.len()
                                    {
                                        f.answers.remove(i);
                                        f.watch(cx);
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                    }),
            );
        }
        if form.answers.len() < Poll::MAX_ANSWERS {
            answers = answers.child(
                div().child(
                    Button::new("vpoll-add", "Add another answer")
                        .small()
                        .ghost()
                        .icon("add")
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(f) = this.poll_form.as_mut()
                                && f.answers.len() < Poll::MAX_ANSWERS
                            {
                                let field = PollForm::answer(cx);
                                let focus = field.focus_handle(cx);
                                f.answers.push(field);
                                f.watch(cx);
                                window.focus(&focus, cx);
                            }
                            cx.notify();
                        })),
                ),
            );
        }
        let selected = DURATIONS
            .iter()
            .position(|(h, _)| *h == form.hours)
            .unwrap_or(3);
        let entity = cx.entity().downgrade();
        let duration = Select::new(
            "vpoll-duration",
            DURATIONS
                .iter()
                .map(|(_, l)| (*l).to_owned())
                .collect::<Vec<String>>(),
            selected,
        )
        .large()
        .label("Duration")
        .on_change(move |i, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                if let Some(f) = this.poll_form.as_mut() {
                    f.hours = DURATIONS.get(i).map_or(DEFAULT_HOURS, |(h, _)| *h);
                }
                cx.notify();
            });
        });
        let entity = cx.entity().downgrade();
        let multi = Switch::new("vpoll-multi", form.multi, "Allow multiple answers").on_change(
            move |on, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    if let Some(f) = this.poll_form.as_mut() {
                        f.multi = on;
                    }
                    cx.notify();
                });
            },
        );
        let ready = form.draft(cx).is_some();
        let this = cx.entity().downgrade();
        Some(
            Dialog::new("vpoll", "Create a poll", move |window, cx| {
                let _ = this.update(cx, |c, cx| c.close_poll(window, cx));
            })
            .ruled()
            .autofocus(&form.question.focus_handle(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(16.))
                    .child(labelled("Question", form.question.clone()))
                    .child(labelled("Answers", answers))
                    .child(labelled("Duration", div().w(theme::sp(200.)).child(duration)))
                    .child(multi)
                    .child(dialog_text(
                        "Everyone in the channel can see who voted for each answer. Polls aren't end-to-end encrypted.",
                    )),
            )
            .footer(
                Button::new("vpoll-cancel", "Cancel")
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.close_poll(window, cx))),
            )
            .footer(
                Button::new("vpoll-post", "Post")
                    .primary()
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, window, cx| this.post_poll(window, cx))),
            )
            .into_any_element(),
        )
    }

    fn vote(&mut self, id: u64, answers: Vec<usize>, cx: &mut Context<Self>) {
        self.poll_picks.remove(&id);
        self.act(id, Action::Vote(answers), cx);
        cx.notify();
    }

    /// Who chose `answer`, in a card by the pointer.
    fn poll_voters(
        &mut self,
        title: String,
        voters: &[u64],
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        let me = view.board.standing.me;
        let names: Vec<String> = voters
            .iter()
            .map(|id| {
                if *id == me {
                    "You".to_owned()
                } else {
                    view.members
                        .iter()
                        .find(|x| x.id == *id)
                        .map_or("Someone".into(), |x| x.username.clone())
                }
            })
            .collect();
        let mut items = vec![Item::custom(move |_, _| {
            div()
                .px(theme::sp(8.))
                .py(theme::sp(4.))
                .max_w(theme::sp(240.))
                .truncate()
                .child(crate::ui::overline(title.clone()))
                .into_any_element()
        })];
        for name in names {
            items.push(Item::custom(move |_, _| {
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(8.))
                    .h(theme::sp(28.))
                    .px(theme::sp(8.))
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(theme::TEXT)
                    .child(
                        Icon::new("person")
                            .size(theme::sp(16.))
                            .color(theme::TEXT_3),
                    )
                    .child(div().truncate().child(name.clone()))
                    .into_any_element()
            }));
        }
        crate::ui::context_menu::open_card(at, items, window, cx);
    }

    /// The poll in message `m`.
    pub(super) fn poll_card(
        &mut self,
        m: &Message,
        poll: &Poll,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let me = view.board.standing.me;
        let now = super::super::session::now_ms();
        let closed = poll.closed(now);
        let mine = poll.chosen(me);
        let voted = !mine.is_empty();
        let results = voted || closed;
        let total = poll.voters();
        let picks = self.poll_picks.get(&m.id).cloned().unwrap_or_default();
        let id = m.id;
        let base = (id as usize).wrapping_mul(16);
        // The server says who may vote; a refusal shows as the box's notice.
        let can_vote = !closed;
        // The most-chosen answers lead once it closes, as Discord marks them.
        let top = poll
            .answers
            .iter()
            .map(|a| a.voters.len())
            .max()
            .unwrap_or(0);
        let mut rows = div().flex().flex_col().gap(theme::sp(8.));
        for (i, answer) in poll.answers.iter().enumerate() {
            let count = answer.voters.len();
            let share = percent(count, total);
            let chosen = mine.contains(&i);
            let picked = picks.contains(&i);
            let winner = closed && count > 0 && count == top;
            let row = div()
                .id(("vpoll-answer", base + i))
                .relative()
                .flex()
                .items_center()
                .gap(theme::sp(10.))
                .min_h(theme::sp(40.))
                .px(theme::sp(12.))
                .rounded(theme::RADIUS_CONTROL)
                .overflow_hidden()
                .border_1()
                .border_color(if picked || chosen {
                    theme::ACCENT
                } else {
                    theme::BORDER
                })
                .bg(theme::SURFACE)
                .text_size(theme::TEXT_BODY);
            let row = if results {
                let voters = answer.voters.clone();
                let title = format!("Voted for “{}”", answer.text);
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .bottom_0()
                        .w(gpui::relative(share as f32 / 100.))
                        .bg(if chosen || winner {
                            theme::ACCENT_TINT
                        } else {
                            theme::MUTED_FILL
                        }),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme::TEXT)
                        .when(chosen || winner, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(answer.text.clone()),
                )
                .when(chosen, |d| {
                    d.child(
                        div().relative().child(
                            Icon::new("check_circle")
                                .fill(true)
                                .size(theme::sp(18.))
                                .color(theme::ACCENT),
                        ),
                    )
                })
                .child(
                    div()
                        .id(("vpoll-count", base + i))
                        .relative()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_2)
                        .when(count > 0, |d| {
                            d.keyboard()
                                .role(gpui::Role::Button)
                                .aria_label(SharedString::from(format!(
                                    "{}, {share}%. Show who voted",
                                    votes(count)
                                )))
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                    use crate::ui::context_menu as menu;
                                    let key =
                                        SharedString::from(format!("vpoll-count-{}", base + i));
                                    if menu::toggle(key.clone(), e, window, cx) {
                                        this.poll_voters(
                                            title.clone(),
                                            &voters,
                                            e.position(),
                                            window,
                                            cx,
                                        );
                                        menu::opened_by(key, cx);
                                    }
                                }))
                        })
                        .child(format!("{} · {share}%", votes(count))),
                )
            } else {
                let multi = poll.multi;
                row.when(can_vote, |d| {
                    d.keyboard()
                        .role(if multi {
                            gpui::Role::CheckBox
                        } else {
                            gpui::Role::RadioButton
                        })
                        .aria_label(SharedString::from(answer.text.clone()))
                        .cursor_pointer()
                        .hover(|s| s.border_color(theme::CONTROL_HOVER))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let picks = this.poll_picks.entry(id).or_default();
                            if multi {
                                if let Some(at) = picks.iter().position(|p| *p == i) {
                                    picks.remove(at);
                                } else {
                                    picks.push(i);
                                    picks.sort_unstable();
                                }
                            } else {
                                *picks = vec![i];
                            }
                            cx.notify();
                        }))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme::TEXT)
                        .child(answer.text.clone()),
                )
                .child(
                    Icon::new(match (multi, picked) {
                        (true, true) => "check_box",
                        (true, false) => "check_box_outline_blank",
                        (false, true) => "radio_button_checked",
                        (false, false) => "radio_button_unchecked",
                    })
                    .size(theme::sp(20.))
                    .color(if picked { theme::ACCENT } else { theme::TEXT_3 }),
                )
            };
            rows = rows.child(row);
        }
        let status = if closed {
            format!("{} · Poll closed", votes(total))
        } else if poll.ends_at > 0 {
            format!("{} · {}", votes(total), time_left(poll.ends_at, now))
        } else {
            votes(total)
        };
        let can_end = !closed && (m.author_id == me || view.text.can_manage);
        let mut footer = div().flex().items_center().gap(theme::sp(8.)).child(
            div()
                .flex_1()
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_3)
                .child(status),
        );
        if can_end {
            footer = footer.child(
                Button::new(("vpoll-end", base), "End poll")
                    .small()
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| this.act(id, Action::EndPoll, cx))),
            );
        }
        if voted && can_vote {
            footer = footer.child(
                Button::new(("vpoll-unvote", base), "Remove vote")
                    .small()
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| this.vote(id, Vec::new(), cx))),
            );
        } else if can_vote {
            footer = footer.child(
                Button::new(("vpoll-vote", base), "Vote")
                    .small()
                    .primary()
                    .disabled(picks.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let picks = this.poll_picks.get(&id).cloned().unwrap_or_default();
                        if !picks.is_empty() {
                            this.vote(id, picks, cx);
                        }
                    })),
            );
        }
        div()
            .id(("vpoll", base))
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("Poll: {}", poll.question)))
            .mt(theme::sp(4.))
            .w_full()
            .max_w(theme::sp(440.))
            .flex()
            .flex_col()
            .gap(theme::sp(12.))
            .p(theme::sp(16.))
            .rounded(theme::RADIUS_PANEL)
            .border_1()
            .border_color(theme::BORDER)
            .bg(theme::RAISED)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(2.))
                    .child(
                        div()
                            .text_size(theme::TEXT_TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT)
                            .child(poll.question.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(if poll.multi {
                                "Select one or more answers"
                            } else {
                                "Select one answer"
                            }),
                    ),
            )
            .child(rows)
            .child(footer)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_and_time_read_like_discord() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(2, 3), 67);
        assert_eq!(time_left(0, 0), "1m left");
        assert_eq!(time_left(90 * 60_000, 0), "1h left");
        assert_eq!(time_left(47 * 3_600_000, 0), "47h left");
        assert_eq!(time_left(72 * 3_600_000, 0), "3d left");
        assert_eq!(votes(1), "1 vote");
        assert_eq!(votes(4), "4 votes");
    }

    #[test]
    fn a_poll_needs_a_question_and_two_answers() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(drafted("", &a(&["x", "y"]), false, 24).is_none());
        assert!(drafted("Lunch?", &a(&["x", " "]), false, 24).is_none());
        let p = drafted(" Lunch? ", &a(&["x", "", " y "]), true, 8).unwrap();
        assert_eq!(
            (p.question.as_str(), p.answers, p.multi, p.hours),
            ("Lunch?", a(&["x", "y"]), true, 8)
        );
        assert!(drafted("q", &a(&["x", &"y".repeat(56)]), false, 24).is_none());
    }
}
