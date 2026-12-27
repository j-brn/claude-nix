//! The questions and the fake tmux setup the terminal tests share.

use std::path::PathBuf;
use std::process;
use std::sync::Mutex;

use test_support::{Tmux, Zenity, short_socket_dir};

use super::display::Terminal;
use super::input::View;
use super::wire::Question;
use crate::prompt::Prompt;
use crate::prompt::tests::zenity;

pub(super) const ROWS: [[&str; 3]; 2] = [["/r/a", "new", "alpha"], ["/r/b", "", "beta"]];

pub(super) fn question<'a>(pick: bool, label: &'a str, text: &'a str) -> Question<'a> {
    Question {
        pick,
        timeout: 5,
        title: "T",
        label,
        text,
        context: "",
        rows: if pick { ROWS.to_vec() } else { Vec::new() },
    }
}

pub(super) fn numbered(count: usize) -> String {
    (1..=count)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn shapes() -> Vec<Question<'static>> {
    vec![
        question(false, "", "run?"),
        question(false, "Window", "run?"),
        question(true, "", "start?"),
        question(true, "Window", "start?"),
        Question {
            rows: Vec::new(),
            ..question(true, "", "start?")
        },
    ]
}

pub(super) fn whole(question: &Question) -> View {
    View::Prompt {
        top: 0,
        page: 0,
        from: 0,
        to: question.rows.len() + question.entries().len(),
    }
}

pub(super) const KILL: [&str; 3] = ["kill-session", "-t", "$1"];
pub(super) const SCREEN: &str = "$ claude\nasks to run";

pub(super) fn setup(name: &str, timeout: u32) -> (Prompt, Tmux, Zenity, PathBuf) {
    let z = zenity(&format!("tmux-{name}"));
    let base = z.path().parent().unwrap().to_path_buf();
    let tmux = Tmux::install(&base);
    let dir = short_socket_dir(&base).join("claude-prompt");
    let socket = dir.join(format!("{}.sock", process::id()));
    let mut prompt = Prompt::new(z.path(), timeout);

    prompt.terminal = Some(Terminal {
        tmux: tmux.path(),
        socket: None,
        server: "77".into(),
        pane: "%3".into(),
        dir,
        display: None,
        origin: None,
        last_shown: Mutex::default(),
    });

    (prompt, tmux, z, socket)
}
