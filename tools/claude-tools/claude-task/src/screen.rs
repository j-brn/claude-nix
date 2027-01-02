//! What the launcher reads from a child's screen, and the strip's text and F12 order.

use std::collections::HashMap;
use std::iter;
use std::time::{Duration, Instant};

use host_service::task;

use crate::request::Row;

const PROMPT_MARKERS: [&str; 2] = [">", "❯"];
pub(crate) const DIALOG_AFTER: Duration = Duration::from_secs(20);
pub(crate) const NUDGE: &str = "continue";
/// The texts that show Claude Code's agents screen: the hint in its empty input, and the note
/// above its list, which stays while something is typed.
const AGENTS_SCREEN: [&str; 2] = [
    "describe a task for a new session",
    "Your session moved to the background",
];

#[derive(Debug, PartialEq)]
pub(crate) enum Viewed {
    Meta,
    Session(String),
    // A session that is none of the task's, such as a host prompt's.
    Prompt,
    // A dead view pane, a client that has not attached, or a failed tmux call.
    Unknown,
}

/// What `dialog` needs to know about a child besides its screen clock and package state.
#[derive(Clone, Copy)]
pub(crate) struct Facts {
    pub(crate) running: bool,
    pub(crate) prompt: bool,
    pub(crate) listed: bool,
}

/// Whether a child may sit at a dialog of its own: its session runs, it holds no host prompt,
/// its screen has not changed since `changed` for `DIALOG_AFTER`, and it has no usable
/// `status.md` (`listed` is false) or its current package is `working`.
pub(crate) fn dialog(
    facts: Facts,
    changed: Option<Instant>,
    now: Instant,
    state: Option<&str>,
) -> bool {
    facts.running
        && !facts.prompt
        && changed.is_some_and(|changed| now.saturating_duration_since(changed) >= DIALOG_AFTER)
        && (!facts.listed || state == Some("working"))
}

/// Whether `after`, a child's screen after a nudge was pasted, has exactly one more line than
/// `before` that reads as a prompt marker, a space and `NUDGE` once box-drawing characters and
/// spaces around it are cut.
pub(crate) fn nudge_landed(before: &str, after: &str) -> bool {
    let prompts = |screen: &str| {
        screen
            .lines()
            .filter(|line| {
                let line =
                    line.trim_matches(|c| c == ' ' || ('\u{2500}'..='\u{257f}').contains(&c));

                PROMPT_MARKERS.iter().any(|marker| {
                    line.strip_prefix(*marker)
                        .and_then(|rest| rest.strip_prefix(' '))
                        == Some(NUDGE)
                })
            })
            .count()
    };

    prompts(after) == prompts(before) + 1
}

/// Whether `screen` shows Claude Code's agents screen, however narrow panes wrap its texts.
pub(crate) fn agents_screen(screen: &str) -> bool {
    let words: Vec<&str> = screen.split_whitespace().collect();
    let screen = words.join(" ");

    AGENTS_SCREEN.iter().any(|text| screen.contains(text))
}

/// Records a look at a child's screen at `now` and returns when its hash last changed; a look
/// that saw nothing (`None`) forgets the child, so its clock restarts at the next look.
pub(crate) fn screen_seen(
    screens: &mut HashMap<String, (u64, Instant)>,
    slug: &str,
    hash: Option<u64>,
    now: Instant,
) -> Option<Instant> {
    let Some(hash) = hash else {
        screens.remove(slug);
        return None;
    };
    let (last, changed) = screens.entry(slug.into()).or_insert((hash, now));

    if *last != hash {
        *last = hash;
        *changed = now;
    }

    Some(*changed)
}

// The session F12 shows next: meta, then the running sessions in strip order, then meta again,
// which is the empty value. tmux reads it into the view's command, so only a session slug goes.
pub(crate) fn next_view<'a>(viewed: &Viewed, rows: &'a [Row]) -> &'a str {
    let mut sessions = rows
        .iter()
        .filter(|row| task::is_session(row.slug.as_bytes()));
    let found = match viewed {
        Viewed::Meta => true,
        Viewed::Session(viewed) => sessions.any(|row| row.slug == *viewed),
        Viewed::Prompt | Viewed::Unknown => false,
    };

    if !found {
        return "";
    }

    sessions
        .find(|row| row.session == "running")
        .map_or("", |row| &row.slug)
}

/// The one word the strip and the panel give a session's state.
pub(crate) fn word(row: &Row) -> &'static str {
    if row.prompt {
        "prompt"
    } else if row.session == "exited" {
        "exited"
    } else if row.view && row.state.is_none_or(|state| state == "working") {
        "view"
    } else if row.dialog {
        "dialog?"
    } else if row.busy.is_some() {
        "busy"
    } else {
        row.state.unwrap_or("running")
    }
}

// tmux applies `#[...]` styles in the value; a session slug, the task id and its name never hold
// a `#`, and every other word is the launcher's own.
pub(crate) fn strip_line(viewed: &Viewed, rows: &[Row], named: Option<(&str, &str)>) -> String {
    let mark = |marked: bool| if marked { "> " } else { "" };
    let mut meta = format!("{}meta", mark(*viewed == Viewed::Meta));

    if let Some((name, id)) = named {
        meta.push_str(&format!(" {name} ({id})"));
    }
    let children = rows
        .iter()
        .filter(|row| task::is_session(row.slug.as_bytes()))
        .map(|row| {
            let mark = mark(matches!(viewed, Viewed::Session(session) if *session == row.slug));
            let state = word(row);

            match row.done.zip(row.total) {
                Some((done, total)) => format!("{mark}{} {state} {done}/{total}", row.slug),
                None => format!("{mark}{} {state}", row.slug),
            }
        });
    let prompt = (*viewed == Viewed::Prompt).then(|| "view: (prompt)".to_owned());
    let parts: Vec<String> = iter::once(meta).chain(children).chain(prompt).collect();

    parts.join(" | ")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn row(slug: &str, session: &'static str, prompt: bool, state: Option<&'static str>) -> Row {
        Row {
            slug: slug.into(),
            session,
            prompt,
            dialog: false,
            busy: None,
            view: false,
            package: Some("#(touch x)#[fg=red]#{pane_title}".into()),
            state,
            done: state.map(|_| 2),
            total: state.map(|_| 5),
            age: Some(7),
            packages: Vec::new(),
        }
    }

    #[test]
    fn strip_shows_only_slugs_and_the_launchers_words() {
        let mut rows = [
            row("app", "running", true, Some("working")),
            row("lib_rs", "exited", false, Some("working")),
            row("a-b_C", "running", false, Some("parked")),
            row("spare", "running", false, Some("working")),
            row("idle", "running", false, None),
            row("gone", "exited", true, None),
            row("x#[fg=red]", "running", false, None),
            row("builds", "running", false, Some("working")),
            row("looked-at", "running", false, Some("working")),
            row("asks", "running", false, Some("waiting")),
        ];

        rows[3].dialog = true;
        rows[7].busy = Some(7);
        rows[8] = Row {
            dialog: true,
            busy: Some(7),
            view: true,
            ..rows[8].clone()
        };
        rows[9].view = true;
        assert_eq!(
            strip_line(&Viewed::Meta, &rows, None),
            "> meta | app prompt 2/5 | lib_rs exited 2/5 | a-b_C parked 2/5 | \
             spare dialog? 2/5 | idle running | gone prompt | builds busy 2/5 | \
             looked-at view 2/5 | asks waiting 2/5"
        );
        assert_eq!(
            strip_line(&Viewed::Session("lib_rs".into()), &rows[..2], None),
            "meta | app prompt 2/5 | > lib_rs exited 2/5"
        );
        assert_eq!(
            strip_line(&Viewed::Prompt, &rows[..2], None),
            "meta | app prompt 2/5 | lib_rs exited 2/5 | view: (prompt)"
        );
        assert_eq!(
            strip_line(&Viewed::Prompt, &[], None),
            "meta | view: (prompt)"
        );
        assert_eq!(
            strip_line(&Viewed::Unknown, &rows[..1], None),
            "meta | app prompt 2/5"
        );
        for unlisted in ["prompt", "(x)", "x#[fg=red]"] {
            assert_eq!(
                strip_line(&Viewed::Session(unlisted.into()), &rows, None),
                strip_line(&Viewed::Unknown, &rows, None),
                "{unlisted}"
            );
        }
        assert_eq!(strip_line(&Viewed::Meta, &[], None), "> meta");
        assert_eq!(
            strip_line(
                &Viewed::Prompt,
                &rows[..1],
                Some(("alpha", "task-1211-1030"))
            ),
            "meta alpha (task-1211-1030) | app prompt 2/5 | view: (prompt)"
        );
    }

    #[test]
    fn strip_marks_a_viewed_line_session() {
        let rows = [
            row("app", "running", false, Some("working")),
            row("app+api", "running", false, Some("waiting")),
        ];

        assert_eq!(
            strip_line(&Viewed::Session("app+api".into()), &rows, None),
            "meta | app working 2/5 | > app+api waiting 2/5"
        );
        assert_eq!(
            strip_line(&Viewed::Session("app".into()), &rows, None),
            "meta | > app working 2/5 | app+api waiting 2/5"
        );
    }

    #[test]
    fn f12_cycles_from_meta_through_the_running_sessions_back_to_meta() {
        let rows = [
            row("gone", "exited", false, None),
            row("app", "running", true, None),
            row("x#[fg=red]", "running", false, None),
            row("lib_rs", "exited", false, None),
            row("app+api", "running", false, None),
            row("spare", "exited", false, None),
        ];
        let session = |slug: &str| Viewed::Session(slug.into());

        assert_eq!(next_view(&Viewed::Meta, &rows), "app");
        assert_eq!(next_view(&session("app"), &rows), "app+api");
        assert_eq!(next_view(&session("app+api"), &rows), "");
        // A viewed session that exited in the meantime keeps its place in the order.
        assert_eq!(next_view(&session("gone"), &rows), "app");
        assert_eq!(next_view(&session("lib_rs"), &rows), "app+api");
        assert_eq!(next_view(&session("spare"), &rows), "");
        assert_eq!(next_view(&Viewed::Prompt, &rows), "");
        assert_eq!(next_view(&Viewed::Unknown, &rows), "");
        assert_eq!(next_view(&session("x#[fg=red]"), &rows), "");
        assert_eq!(next_view(&session("stray"), &rows), "");
        assert_eq!(next_view(&Viewed::Meta, &rows[..1]), "");
        assert_eq!(next_view(&Viewed::Meta, &[]), "");
        assert_eq!(
            next_view(&Viewed::Meta, &[row("x#[fg=red]", "running", false, None)]),
            ""
        );

        let positions = [Viewed::Meta, Viewed::Prompt, Viewed::Unknown]
            .into_iter()
            .chain(rows.iter().map(|row| session(&row.slug)));

        for viewed in positions {
            for start in 0..rows.len() {
                let next = next_view(&viewed, &rows[start..]);

                assert!(
                    next.is_empty() || task::is_session(next.as_bytes()),
                    "{viewed:?} {start}"
                );
            }
        }
    }

    #[test]
    fn the_screen_clock_restarts_on_a_change_or_a_missed_look() {
        let mut screens = HashMap::new();
        let t0 = Instant::now();
        let at = |seconds| t0 + Duration::from_secs(seconds);

        assert_eq!(screen_seen(&mut screens, "app", Some(1), t0), Some(t0));
        assert_eq!(
            screen_seen(&mut screens, "lib_rs", Some(1), at(5)),
            Some(at(5))
        );
        assert_eq!(screen_seen(&mut screens, "app", Some(1), at(20)), Some(t0));
        let up = Facts {
            running: true,
            prompt: false,
            listed: false,
        };
        assert!(dialog(up, Some(t0), at(20), None));
        assert_eq!(
            screen_seen(&mut screens, "app", Some(2), at(21)),
            Some(at(21))
        );
        assert_eq!(
            screen_seen(&mut screens, "app", Some(2), at(30)),
            Some(at(21))
        );
        assert_eq!(screen_seen(&mut screens, "app", None, at(31)), None);
        assert_eq!(
            screen_seen(&mut screens, "app", Some(2), at(32)),
            Some(at(32))
        );
        assert_eq!(
            screen_seen(&mut screens, "lib_rs", Some(1), at(32)),
            Some(at(5))
        );
    }

    #[test]
    fn dialog_needs_all_four_conditions() {
        let now = Instant::now() + Duration::from_secs(100);
        let still = Some(now - DIALOG_AFTER);

        let up = Facts {
            running: true,
            prompt: false,
            listed: false,
        };
        let listed = Facts { listed: true, ..up };

        assert!(dialog(up, still, now, None));
        assert!(dialog(listed, still, now, Some("working")));
        assert!(!dialog(
            Facts {
                running: false,
                ..up
            },
            still,
            now,
            None
        ));
        assert!(!dialog(Facts { prompt: true, ..up }, still, now, None));
        assert!(!dialog(up, None, now, None));
        assert!(!dialog(
            up,
            Some(now - DIALOG_AFTER + Duration::from_millis(1)),
            now,
            None
        ));
        assert!(!dialog(up, Some(now), now - DIALOG_AFTER, None));
        for state in [None, Some("waiting"), Some("parked"), Some("done")] {
            assert!(!dialog(listed, still, now, state), "{state:?}");
        }
    }

    #[test]
    fn the_agents_screen_shows_by_its_hint_or_its_note_at_any_width() {
        for shown in [
            "  Completed\n────\n❯ describe a task for a new session\n────\n  ? for shortcuts\n",
            "──────\n❯ describe a task for a new\nsession\n",
            "  Your session moved to the background · enter to open\n❯ continue\n  enter to create\n",
            "  Your session moved to the\n  background · enter to open\n❯ continue\n",
        ] {
            assert!(agents_screen(shown), "{shown}");
        }
        for other in ["", "Done.\n❯ \n  ← 1 agent\n", "❯ describe a task\n"] {
            assert!(!agents_screen(other), "{other}");
        }
    }

    #[test]
    fn the_nudge_lands_only_as_one_more_whole_prompt_line() {
        let idle = "Done.\n\n╭────────────────╮\n│ >              │\n╰────────────────╯\n  ? for shortcuts\n";
        let pasted = "Done.\n\n╭────────────────╮\n│ > continue     │\n╰────────────────╯\n  ? for shortcuts\n";

        assert_eq!(PROMPT_MARKERS, [">", "❯"]);
        assert!(nudge_landed(idle, pasted));
        assert!(nudge_landed("❯ \n", "────\n❯ continue\n────\n"));
        assert!(nudge_landed("", "  > continue  \n"));

        let dialog =
            "Do you want to make this edit?\n❯ 1. Yes\n  2. No, and tell Claude what to do\n";
        assert!(!nudge_landed(dialog, dialog));
        assert!(!nudge_landed(
            dialog,
            "Do you want to make this edit?\n  1. Yes\n❯ 2. continue\n"
        ));

        for marker in ["", "$", "»", ">>", "-"] {
            assert!(
                !nudge_landed(idle, &format!("│ {marker} continue │\n")),
                "{marker}"
            );
        }
        assert!(!nudge_landed(idle, "│ continue     │\n"));

        let once = "> continue\nWorking...\n\n> \n";
        assert!(!nudge_landed(once, once));
        assert!(!nudge_landed(
            once,
            "> continue\nWorking...\n\n> continue\n> continue\n"
        ));
        assert!(nudge_landed(once, "> continue\nWorking...\n\n> continue\n"));

        for echoed in [
            "continue\n",
            "  continue\n",
            "Echo: continue\n",
            "> continue later\n",
            ">continue\n",
            ">  continue\n",
            "> continue.\n",
        ] {
            assert!(!nudge_landed(idle, echoed), "{echoed}");
        }
    }
}
