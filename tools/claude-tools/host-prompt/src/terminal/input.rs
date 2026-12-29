//! The keys of a prompt, and what each does in the question on screen.

use std::str;
use std::time::{Duration, Instant};

use ratatui_core::style::{Color, Style};

use super::wire::{DENY, Question, UNLOCK};

pub(super) const SETTLE_MS: u16 = 20;
pub(super) const SETTLE: Duration = Duration::from_millis(SETTLE_MS as u64);
pub(super) const GREEN: Style = Style::new().fg(Color::Indexed(2));
pub(super) const RED: Style = Style::new().fg(Color::Indexed(1));
pub(super) const YELLOW: Style = Style::new().fg(Color::Indexed(3));
pub(super) const QUIET: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Up,
    Down,
    Space,
    Enter,
    Esc,
    Tab,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Move(usize),
    Scroll(usize),
    Toggle(usize),
    Done,
    Reply(&'static str),
    Show(View),
    Disarm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum View {
    // `from..to` are the marker positions that can be used in this frame, and `page` is 0 when
    // the whole question is in it.
    Prompt {
        top: usize,
        page: usize,
        from: usize,
        to: usize,
    },
    Screen {
        top: usize,
        page: usize,
    },
}

impl View {
    pub(super) const UNSEEN: Self = Self::Prompt {
        top: 0,
        page: 0,
        from: 0,
        to: 0,
    };
}

impl Question<'_> {
    // The one list that both `layout` and `act` index, so a highlighted line acts as it reads.
    pub(super) fn entries(&self) -> Vec<(&str, Style, Act)> {
        if self.pick {
            return vec![
                ("Continue", GREEN, Act::Done),
                ("Cancel", RED, Act::Reply(DENY)),
            ];
        }

        if self.unlock.is_some() {
            return vec![
                ("Unlock", GREEN, Act::Reply(UNLOCK)),
                ("Deny", RED, Act::Reply(DENY)),
            ];
        }

        let mut entries = vec![("Allow", GREEN, Act::Reply("allow"))];

        if !self.label.is_empty() {
            entries.push((self.label, YELLOW, Act::Reply("extra")));
        }

        entries.push(("Deny", RED, Act::Reply(DENY)));

        entries
    }

    pub(super) fn act(&self, key: Key, at: usize, fits: bool, view: View) -> Option<Act> {
        let rows = self.rows.len();
        let (top, page, from, to) = match view {
            View::Prompt {
                top,
                page,
                from,
                to,
            } => (top, page, from, to),
            View::Screen { top, page } => {
                let scroll = |top| Some(Act::Show(View::Screen { top, page }));

                // Nothing here answers: the screen shows text the session wrote.
                return match key {
                    Key::Esc => Some(Act::Reply(DENY)),
                    Key::Tab => Some(Act::Show(View::UNSEEN)),
                    Key::Space | Key::Enter => Some(Act::Disarm),
                    _ if !fits => None,
                    Key::Up => scroll(top.saturating_sub(1)),
                    Key::Down => scroll(top.saturating_add(1)),
                    Key::PageUp => scroll(top.saturating_sub(page)),
                    Key::PageDown => scroll(top.saturating_add(page)),
                };
            }
        };
        let scrolls = page > 0;
        let usable = (from..to).contains(&at);
        let any = from < to;

        match key {
            Key::Esc => Some(Act::Reply(DENY)),
            Key::Tab if fits && !self.context.is_empty() => Some(Act::Show(View::Screen {
                top: usize::MAX,
                page: 0,
            })),
            Key::PageUp if fits && scrolls => Some(Act::Scroll(top.saturating_sub(page))),
            Key::PageDown if fits && scrolls => Some(Act::Scroll(top.saturating_add(page))),
            Key::Tab | Key::PageUp | Key::PageDown => Some(Act::Disarm),
            _ if !fits => None,
            Key::Up if usable && at > from => Some(Act::Move(at - 1)),
            Key::Up if !usable && any => Some(Act::Move(to - 1)),
            Key::Up if scrolls => Some(Act::Scroll(top.saturating_sub(1))),
            Key::Down if usable && at + 1 < to => Some(Act::Move(at + 1)),
            Key::Down if !usable && any => Some(Act::Move(from)),
            Key::Down if scrolls => Some(Act::Scroll(top.saturating_add(1))),
            Key::Up | Key::Down => Some(Act::Move(at)),
            Key::Space | Key::Enter if !usable => None,
            Key::Space => (at < rows).then_some(Act::Toggle(at)),
            Key::Enter => self
                .entries()
                .get(at.checked_sub(rows)?)
                .map(|&(_, _, act)| act),
        }
    }

    pub(super) fn answers(&self, fits: bool, view: View) -> bool {
        fits && matches!(view, View::Prompt { to, .. } if to > self.rows.len())
    }
}

/// The Esc key where a password may be typed: a read of its own that nothing follows for a moment.
#[derive(Default)]
pub(super) struct EscKey(Option<Instant>);

impl EscKey {
    pub(super) fn feed(&mut self, read: &[u8], now: Instant) {
        self.0 = (read == b"\x1b" && self.0.is_none()).then_some(now);
    }

    /// Whether the key was typed. `idle` says that the last wait for input ended without any.
    pub(super) fn tick(&mut self, now: Instant, idle: bool) -> bool {
        idle && self
            .0
            .take_if(|since| now.saturating_duration_since(*since) >= SETTLE)
            .is_some()
    }

    /// Whether [`EscKey::tick`] has to look again after a short wait.
    pub(super) fn is_settling(&self) -> bool {
        self.0.is_some()
    }
}

pub(super) struct Input {
    pub(super) armed: bool,
    quiet_since: Instant,
    pub(super) held: Option<(Key, Instant)>,
}

impl Input {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            armed: false,
            quiet_since: now,
            held: None,
        }
    }

    // Only after a poll found stdin quiet: a stalled pass must not let a key outrun bytes
    // already behind it.
    pub(super) fn tick(&mut self, now: Instant, idle: bool) -> Option<Key> {
        if !idle {
            return None;
        }

        if now.saturating_duration_since(self.quiet_since) >= QUIET {
            self.armed = true;
        }

        self.held
            .take_if(|(_, since)| now.saturating_duration_since(*since) >= SETTLE)
            .map(|(key, _)| key)
    }

    pub(super) fn disarm(&mut self, now: Instant) {
        self.armed = false;
        self.quiet_since = now;
        self.held = None;
    }

    pub(super) fn feed(&mut self, chunk: &[u8], now: Instant) {
        if !self.armed {
            self.quiet_since = now;
            return;
        }

        let key = match chunk {
            _ if self.held.is_some() => return self.disarm(now),
            b"\x1b[A" => Key::Up,
            b"\x1b[B" => Key::Down,
            b" " => Key::Space,
            b"\r" | b"\n" => Key::Enter,
            b"\x1b" => Key::Esc,
            b"\t" => Key::Tab,
            b"\x1b[5~" => Key::PageUp,
            b"\x1b[6~" => Key::PageDown,
            _ => return self.disarm(now),
        };

        self.held = Some((key, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::fixture::{question, shapes, whole};

    #[test]
    fn input_arms_after_a_quiet_second() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut input = Input::new(t);

        input.feed(b"\r", at(500));
        assert_eq!(input.tick(at(1200), true), None);
        assert!(!input.armed);
        input.feed(b"\r", at(1300));
        assert_eq!(input.tick(at(2299), true), None);
        assert!(!input.armed);
        assert_eq!(input.tick(at(2300), true), None);
        assert!(input.armed);
        input.feed(b"\r", at(2400));
        assert_eq!(input.tick(at(2419), true), None);
        assert_eq!(input.tick(at(2420), true), Some(Key::Enter));
        assert_eq!(input.tick(at(2500), true), None);
        assert!(input.armed);
    }

    fn armed(t: Instant) -> Input {
        let mut input = Input::new(t);

        input.tick(t + QUIET, true);
        assert!(input.armed);

        input
    }

    #[test]
    fn input_takes_one_key_per_whole_read() {
        let t = Instant::now();
        let s = t + QUIET;
        let settled = s + Duration::from_millis(SETTLE_MS.into());

        for (read, key) in [
            (&b"\x1b[A"[..], Key::Up),
            (b"\x1b[B", Key::Down),
            (b" ", Key::Space),
            (b"\r", Key::Enter),
            (b"\n", Key::Enter),
            (b"\x1b", Key::Esc),
            (b"\t", Key::Tab),
            (b"\x1b[5~", Key::PageUp),
            (b"\x1b[6~", Key::PageDown),
        ] {
            let mut input = armed(t);

            input.feed(read, s);
            assert_eq!(input.tick(settled, true), Some(key), "{read:?}");
        }
    }

    #[test]
    fn input_never_answers_a_paste_or_focus_report_split_inside_settle_ms() {
        let t = Instant::now();
        let ms = |n| Duration::from_millis(n);

        for bytes in [
            &b"\x1b[200~y\r\x1b[201~"[..],
            b"\rfoo\r",
            b"\r\r",
            b"\t\r",
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b[I\r",
            b"\r\x1b[I",
            b"\x1b[O\x1b[I",
        ] {
            for split in 0..bytes.len() {
                for idle in [false, true] {
                    let mut input = Input::new(t);
                    let s = t + QUIET;
                    let (first, second) =
                        bytes.split_at(if split == 0 { bytes.len() } else { split });
                    let mut keys = Vec::new();

                    keys.extend(input.tick(s, idle));
                    input.feed(first, s);
                    keys.extend(input.tick(s + ms(1), false));
                    keys.extend(input.tick(s + ms(19), true));

                    if !second.is_empty() {
                        input.feed(second, s + ms(19));
                    }

                    for later in [ms(39), ms(40), QUIET, QUIET * 3] {
                        keys.extend(input.tick(s + later, true));
                    }

                    assert!(keys.is_empty(), "{bytes:?} at {split}, idle {idle}");
                }
            }
        }
    }

    #[test]
    fn input_disarms_on_an_unknown_read_and_drops_the_enter_after_it() {
        let t = Instant::now();
        let s = t + QUIET;
        let ms = |n| Duration::from_millis(n);

        for read in [
            &b"y"[..],
            b"1",
            b"\x03",
            b"\x00",
            b"\t\r",
            b"\x1b[5~\r",
            b"\x1b[5",
            b"\x7f",
            b"\x80",
            b"\x1b[C",
            b"\x1b[1;2A",
            b"\x1b[13u",
            b"\x1b\r",
            b"\x1bOA",
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b[B\r",
        ] {
            let mut input = armed(t);

            input.feed(read, s);
            assert!(!input.armed, "{read:?}");
            input.feed(b"\r", s + ms(100));
            assert_eq!(input.tick(s + ms(200), true), None);
            assert_eq!(input.tick(s + ms(99) + QUIET, true), None);
            assert!(!input.armed);
            assert_eq!(input.tick(s + ms(100) + QUIET, true), None);
            assert!(input.armed);
        }
    }

    #[test]
    fn input_holds_a_key_until_it_settles() {
        let t = Instant::now();
        let s = t + QUIET;
        let ms = |n| Duration::from_millis(n);
        let mut input = armed(t);

        input.feed(b"\x1b", s);
        assert_eq!(input.tick(s + ms(1), true), None);
        input.feed(b"[A", s + ms(1));
        assert!(!input.armed);
        assert_eq!(input.tick(s + ms(100), true), None);

        let mut input = armed(t);

        input.feed(b"\r", s);
        input.disarm(s + ms(5));
        assert_eq!(input.tick(s + ms(100), true), None);
        assert_eq!(input.tick(s + ms(5) + QUIET, true), None);
    }

    #[test]
    fn input_releases_a_key_only_after_an_idle_poll() {
        let t = Instant::now();
        let s = t + QUIET;
        let ms = |n| Duration::from_millis(n);
        let mut input = armed(t);

        input.feed(b"\r", s);
        assert_eq!(input.tick(s + ms(100), false), None);
        input.feed(b"foo\r", s + ms(100));
        assert_eq!(input.tick(s + ms(200), true), None);

        let mut input = armed(t);

        input.feed(b"\r", s);
        assert_eq!(input.tick(s + ms(100), false), None);
        assert_eq!(input.tick(s + ms(120), true), Some(Key::Enter));
        assert_eq!(input.tick(s + ms(200), true), None);
    }

    #[test]
    fn input_arms_only_after_an_idle_poll() {
        let t = Instant::now();
        let late = t + QUIET * 3;
        let mut input = Input::new(t);

        assert_eq!(input.tick(late, false), None);
        assert!(!input.armed);
        input.feed(b"\r", late);
        assert_eq!(input.tick(late + Duration::from_millis(20), true), None);
        assert!(!input.armed);
    }

    const KEYS: [Key; 8] = [
        Key::Up,
        Key::Down,
        Key::Space,
        Key::Enter,
        Key::Esc,
        Key::Tab,
        Key::PageUp,
        Key::PageDown,
    ];

    #[test]
    fn act_follows_the_table() {
        for q in shapes() {
            let n = q.rows.len();
            let extra = !q.pick && !q.label.is_empty();
            let last = n + 1 + usize::from(extra);
            let view = whole(&q);

            assert_eq!(q.entries().len(), last - n + 1);

            for at in 0..=last {
                for key in KEYS {
                    let want = match key {
                        Key::Esc => Some(Act::Reply("deny")),
                        Key::Tab | Key::PageUp | Key::PageDown => Some(Act::Disarm),
                        _ => None,
                    };

                    assert_eq!(q.act(key, at, false, view), want, "{key:?} at {at}");
                }

                let enter = if at < n {
                    None
                } else if at == n {
                    Some(if q.pick {
                        Act::Done
                    } else {
                        Act::Reply("allow")
                    })
                } else if at == last {
                    Some(Act::Reply("deny"))
                } else {
                    Some(Act::Reply("extra"))
                };

                assert_eq!(q.act(Key::Esc, at, true, view), Some(Act::Reply("deny")));
                assert_eq!(
                    q.act(Key::Up, at, true, view),
                    Some(Act::Move(at.saturating_sub(1)))
                );
                assert_eq!(
                    q.act(Key::Down, at, true, view),
                    Some(Act::Move((at + 1).min(last)))
                );
                assert_eq!(
                    q.act(Key::Space, at, true, view),
                    (at < n).then_some(Act::Toggle(at))
                );
                assert_eq!(q.act(Key::Enter, at, true, view), enter, "at {at}");

                for key in [Key::Tab, Key::PageUp, Key::PageDown] {
                    assert_eq!(q.act(key, at, true, view), Some(Act::Disarm));
                }

                let with_screen = Question {
                    context: "screen",
                    rows: q.rows.clone(),
                    ..question(q.pick, q.label, q.text)
                };
                let open = Act::Show(View::Screen {
                    top: usize::MAX,
                    page: 0,
                });

                assert_eq!(with_screen.act(Key::Tab, at, true, view), Some(open));
                assert_eq!(
                    with_screen.act(Key::Tab, at, false, view),
                    Some(Act::Disarm)
                );
                assert_eq!(
                    with_screen.act(Key::PageUp, at, true, view),
                    Some(Act::Disarm)
                );
            }
        }
    }

    #[test]
    fn act_never_answers_from_the_session_screen() {
        for q in shapes() {
            let q = Question {
                context: "> Allow",
                ..q
            };
            let last = q.rows.len() + q.entries().len() - 1;

            for at in 0..=last {
                for fits in [false, true] {
                    for top in [0, 1, 5, usize::MAX] {
                        for page in [0, 3] {
                            let view = View::Screen { top, page };

                            for key in KEYS {
                                let act = q.act(key, at, fits, view);

                                assert!(
                                    !matches!(
                                        act,
                                        Some(
                                            Act::Done
                                                | Act::Toggle(_)
                                                | Act::Move(_)
                                                | Act::Reply("allow" | "extra")
                                        )
                                    ),
                                    "{key:?} at {at} in {view:?}"
                                );
                            }

                            assert_eq!(q.act(Key::Esc, at, fits, view), Some(Act::Reply("deny")));
                            assert_eq!(
                                q.act(Key::Tab, at, fits, view),
                                Some(Act::Show(View::UNSEEN))
                            );

                            for key in [Key::Enter, Key::Space] {
                                assert_eq!(q.act(key, at, fits, view), Some(Act::Disarm));
                            }
                        }
                    }
                }
            }
        }

        let q = question(false, "Window", "run?");
        let at = |top, page| View::Screen { top, page };
        let scrolled = |top| Some(Act::Show(at(top, 3)));

        assert_eq!(q.act(Key::Down, 2, true, at(0, 3)), scrolled(1));
        assert_eq!(q.act(Key::Up, 2, true, at(0, 3)), scrolled(0));
        assert_eq!(q.act(Key::PageUp, 2, true, at(1, 3)), scrolled(0));
        assert_eq!(q.act(Key::PageDown, 2, true, at(1, 3)), scrolled(4));
        assert_eq!(q.act(Key::Down, 2, false, at(1, 3)), None);
    }

    #[test]
    fn act_uses_only_the_stops_of_the_frame() {
        for q in shapes() {
            let q = Question {
                context: "screen",
                ..q
            };
            let n = q.rows.len();
            let count = n + q.entries().len();
            let windows = (0..=n)
                .flat_map(|from| (from..=n).map(move |to| (from, to)))
                .chain((0..=n).map(|from| (from, count)));

            for (from, to) in windows {
                let view = View::Prompt {
                    top: 5,
                    page: 3,
                    from,
                    to,
                };

                for at in 0..count {
                    let usable = (from..to).contains(&at);
                    let case = format!("at {at} in {view:?}");

                    for key in KEYS {
                        let want = match key {
                            Key::Esc => Some(Act::Reply("deny")),
                            Key::Tab => Some(Act::Show(View::Screen {
                                top: usize::MAX,
                                page: 0,
                            })),
                            Key::PageUp => Some(Act::Scroll(2)),
                            Key::PageDown => Some(Act::Scroll(8)),
                            Key::Up if usable && at > from => Some(Act::Move(at - 1)),
                            Key::Up if !usable && from < to => Some(Act::Move(to - 1)),
                            Key::Up => Some(Act::Scroll(4)),
                            Key::Down if usable && at + 1 < to => Some(Act::Move(at + 1)),
                            Key::Down if !usable && from < to => Some(Act::Move(from)),
                            Key::Down => Some(Act::Scroll(6)),
                            Key::Space => (usable && at < n).then_some(Act::Toggle(at)),
                            Key::Enter if usable && at >= n => Some(q.entries()[at - n].2),
                            Key::Enter => None,
                        };
                        let act = q.act(key, at, true, view);
                        let answers = matches!(act, Some(Act::Done | Act::Reply(_)));

                        assert_eq!(act, want, "{key:?} {case}");
                        assert!(!answers || key == Key::Esc || to == count, "{key:?} {case}");

                        let act = q.act(key, at, false, view);
                        let want = match key {
                            Key::Esc => Some(Act::Reply("deny")),
                            Key::Tab | Key::PageUp | Key::PageDown => Some(Act::Disarm),
                            _ => None,
                        };

                        assert_eq!(act, want, "{key:?} {case}, not fitting");
                    }
                }
            }
        }
    }
}
