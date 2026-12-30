//! A yes/no or checklist question on the host, shown by tmux or zenity.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use host_service::{wait, without_ld};

use crate::answer::{Answer, Unlocking};
use crate::limits::{DIALOG_ROWS, OUTPUT_LIMIT, seconds_left};
use crate::terminal::{Asked, DENY, STARTED, Terminal, UNLOCK, UNLOCKED, option};

/// The option that titles the screen of [`Prompt::unlock`].
pub const UNLOCK_TITLE: &str = "--title=Vault locked";

/// A yes/no or checklist question on the host, one at a time: in a tmux session of its
/// own on a terminal attached to the jail session when [`Prompt::with_tmux`] applies, as a
/// zenity dialog otherwise.
pub struct Prompt {
    zenity: PathBuf,
    timeout: u32,
    open: AtomicBool,
    pub(crate) terminal: Option<Terminal>,
}

impl Prompt {
    /// A prompt that runs the zenity binary at `zenity` and waits up to
    /// `timeout` seconds for an answer.
    pub fn new(zenity: PathBuf, timeout: u32) -> Self {
        Self {
            zenity,
            timeout,
            open: AtomicBool::new(false),
            terminal: None,
        }
    }

    /// Shows questions in a tmux session of their own, made through the binary at `tmux`
    /// when one is given, that runs this executable's `prompt` subcommand (see
    /// [`prompt_subcommand`]) and to which the jail session's client is switched for the
    /// question. Takes effect only when the environment has `CLAUDE_JAIL_TMUX=1`, `TMUX`,
    /// `TMUX_PANE` and an absolute `XDG_RUNTIME_DIR`. A question without a client waits for one,
    /// and an open question closes and shows again, for the time it has left, when its client
    /// leaves or another one attaches. A question tmux fails to show still goes to zenity. With
    /// a session slug in `CLAUDE_PROMPT_ORIGIN`, every title starts with it; with an absolute
    /// path in `CLAUDE_PROMPT_DISPLAY` too, a question also shows on a client of the pane that
    /// file names: `TMUX` and `TMUX_PANE` of a pane on another tmux server, one per line, in a
    /// private regular file of this user. From the moment such a question has no client on its
    /// own pane, or waits there because of the other pane, it holds an exclusive flock on
    /// `<session slug>.prompt.lock` beside that file until its answer. Any other question without
    /// a client does the same with the [`pane_wait_lock`] of its pane.
    ///
    /// [`prompt_subcommand`]: crate::prompt_subcommand
    /// [`pane_wait_lock`]: crate::pane_wait_lock
    #[must_use]
    pub fn with_tmux(mut self, tmux: Option<PathBuf>) -> Self {
        self.terminal = tmux.and_then(Terminal::from_env);
        self
    }

    /// How long a question waits for an answer.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout.into())
    }

    /// Whether a question is on screen or waits to be shown.
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }

    /// Shows `text` with the extra zenity `options`, of which a tmux prompt uses only
    /// `--title=` and `--extra-button=`; No is the default answer. A question in tmux is
    /// refused once `alive` says that its requester has left.
    pub fn ask(&self, options: &[&str], text: &str, alive: &dyn Fn() -> bool) -> Answer {
        self.ask_until(self.deadline(), options, text, alive)
    }

    /// Asks like [`Prompt::ask`], but waits for an answer until `deadline`.
    pub fn ask_until(
        &self,
        deadline: Instant,
        options: &[&str],
        text: &str,
        alive: &dyn Fn() -> bool,
    ) -> Answer {
        self.question(deadline, options, text, alive, true)
    }

    /// Asks like [`Prompt::ask_until`] a question that has to be readable to its end. A prompt in
    /// tmux scrolls and takes a yes only at the end, but a dialog may be cut off by the screen, so
    /// for a `text` of more than 35 lines there is none. Where only a dialog could ask, the answer
    /// is [`Answer::NoTerminal`] then, and also without a display. The caller keeps the lines short
    /// enough for a dialog.
    pub fn ask_whole(
        &self,
        deadline: Instant,
        options: &[&str],
        text: &str,
        alive: &dyn Fn() -> bool,
    ) -> Answer {
        let allows_dialog = has_display() && text.lines().count() <= DIALOG_ROWS;

        self.question(deadline, options, text, alive, allows_dialog)
    }

    fn question(
        &self,
        deadline: Instant,
        options: &[&str],
        text: &str,
        alive: &dyn Fn() -> bool,
        allows_dialog: bool,
    ) -> Answer {
        // One question per prompt, so a flood of requests cannot stack up in the pane's queue.
        if self.open.swap(true, Ordering::SeqCst) {
            return Answer::Refused;
        }

        let titled = self.titled(options);
        let options: Vec<&str> = titled.iter().map(String::as_str).collect();
        let shown = self.terminal.as_ref().and_then(|terminal| {
            terminal.show(&Asked {
                kind: "ask",
                options: &options,
                text,
                cells: &[],
                deadline,
                alive,
            })
        });
        let answer = match shown {
            Some(Ok(reply)) => match reply.as_str() {
                "allow" => Answer::Allowed,
                "extra" if !option(&options, "--extra-button=").is_empty() => Answer::Extra,
                _ => Answer::Denied,
            },
            Some(Err(answer)) => answer,
            None if allows_dialog => self.confirm(&options, text, deadline),
            None => Answer::NoTerminal,
        };

        self.open.store(false, Ordering::SeqCst);

        answer
    }

    /// Whether a question goes to a terminal in tmux, so that [`Prompt::unlock`] can ask.
    pub fn has_terminal(&self) -> bool {
        self.terminal.is_some()
    }

    /// Shows `text` below `phrase` with the choice to unlock the vault, reads the password on the
    /// terminal and gives it to the unlock `program`. Of `options` it uses only `--title=`. The
    /// request ends at `deadline`, or once `alive` says that its requester has left; the call returns
    /// only after the screen is gone, which can take longer while somebody still types.
    ///
    /// `None` when there is no terminal to ask on or tmux fails; no dialog is shown then, and no
    /// unlock program was started.
    pub fn unlock(
        &self,
        program: &Path,
        phrase: &str,
        options: &[&str],
        text: &str,
        deadline: Instant,
        alive: &dyn Fn() -> bool,
    ) -> Option<Unlocking> {
        let terminal = self.terminal.as_ref()?;
        let program = program.to_str()?;

        if self.open.swap(true, Ordering::SeqCst) {
            return Some(Unlocking::Refused);
        }

        let titled = self.titled(options);
        let options: Vec<&str> = titled.iter().map(String::as_str).collect();
        let shown = if deadline > Instant::now() {
            terminal.show(&Asked {
                kind: UNLOCK,
                options: &options,
                text,
                cells: &[program, phrase],
                deadline,
                alive,
            })
        } else {
            Some(Err(Answer::NoTerminal))
        };

        self.open.store(false, Ordering::SeqCst);

        Some(match shown? {
            Ok(reply) => match reply.as_str() {
                UNLOCKED => Unlocking::Unlocked,
                STARTED => Unlocking::Started,
                DENY => Unlocking::Denied,
                _ => Unlocking::Ended,
            },
            // It is also the answer for a requester that has left.
            Err(Answer::Refused) if alive() => Unlocking::Refused,
            Err(_) => Unlocking::Ended,
        })
    }

    /// Shows `text` above a checklist with the extra zenity `options` (a tmux prompt uses
    /// only `--title=`) and one checked row per `[path, new, brief]`. `Ok` holds, per row,
    /// whether it stayed checked; `Err` is [`Answer::Denied`], [`Answer::Refused`] or
    /// [`Answer::NoTerminal`] and covers every row. Paths must be distinct and free of `|` and
    /// newlines, and no cell may begin with `-`. A checklist in tmux is refused once `alive`
    /// says that its requester has left.
    ///
    /// # Errors
    ///
    /// Denied when the rows break that rule, on cancel, timeout or a missing display, and
    /// when the answer names anything but a row's path.
    pub fn pick(
        &self,
        options: &[&str],
        text: &str,
        rows: &[[&str; 3]],
        alive: &dyn Fn() -> bool,
    ) -> Result<Vec<bool>, Answer> {
        // zenity reads a leading dash as an option; a separator, newline or repeated path makes the answer ambiguous.
        if rows.iter().flatten().any(|cell| cell.starts_with('-'))
            || rows.iter().any(|row| row[0].contains(['|', '\n']))
            || rows
                .iter()
                .enumerate()
                .any(|(i, row)| rows[..i].iter().any(|other| other[0] == row[0]))
        {
            return Err(Answer::Denied);
        }

        if self.open.swap(true, Ordering::SeqCst) {
            return Err(Answer::Refused);
        }

        let deadline = self.deadline();
        let titled = self.titled(options);
        let options: Vec<&str> = titled.iter().map(String::as_str).collect();
        let shown = self.terminal.as_ref().and_then(|terminal| {
            terminal.show(&Asked {
                kind: "pick",
                options: &options,
                text,
                cells: rows.as_flattened(),
                deadline,
                alive,
            })
        });
        let picked = match shown {
            Some(Ok(reply)) => reply
                .strip_prefix("pick ")
                .and_then(|bits| {
                    bits.bytes()
                        .map(|bit| match bit {
                            b'0' => Some(false),
                            b'1' => Some(true),
                            _ => None,
                        })
                        .collect::<Option<Vec<bool>>>()
                })
                .filter(|picked| picked.len() == rows.len())
                .ok_or(Answer::Denied),
            Some(Err(answer)) => Err(answer),
            None => self
                .checklist(&options, text, rows, deadline)
                .ok_or(Answer::Denied),
        };

        self.open.store(false, Ordering::SeqCst);

        picked
    }

    fn titled(&self, options: &[&str]) -> Vec<String> {
        let origin = self
            .terminal
            .as_ref()
            .and_then(|terminal| terminal.origin.as_ref());
        let mut titled: Vec<String> = options
            .iter()
            .filter(|option| origin.is_none() || !option.starts_with("--title="))
            .map(ToString::to_string)
            .collect();

        if let Some(origin) = origin {
            titled.push(match option(options, "--title=") {
                "" => format!("--title={origin}"),
                title => format!("--title={origin}: {title}"),
            });
        }

        titled
    }

    fn deadline(&self) -> Instant {
        Instant::now() + self.timeout()
    }

    // The working directory of a host helper is the repository, which a jail can write to.
    fn zenity(&self) -> Command {
        let mut command = Command::new(&self.zenity);

        without_ld(&mut command).current_dir("/");

        command
    }

    fn confirm(&self, options: &[&str], text: &str, deadline: Instant) -> Answer {
        let mut command = self.zenity();

        command
            // zenity exits on an argument its locale cannot decode, and `MARK` is not ASCII.
            .env("LC_CTYPE", "C.UTF-8")
            .env_remove("LC_ALL")
            .args(["--question", "--no-markup", "--default-cancel"])
            .arg(format!("--timeout={}", seconds_left(deadline)))
            .args(options)
            .arg(format!("--text={text}"));

        match self.run(command, deadline) {
            Some((status, _)) if status.success() => Answer::Allowed,
            // zenity prints the clicked extra button's label; GLib debug output must not count as a click.
            Some((_, out)) => match options
                .iter()
                .find_map(|option| option.strip_prefix("--extra-button="))
            {
                Some(label) if out == format!("{label}\n").as_bytes() => Answer::Extra,
                _ => Answer::Denied,
            },
            None => Answer::Denied,
        }
    }

    fn checklist(
        &self,
        options: &[&str],
        text: &str,
        rows: &[[&str; 3]],
        deadline: Instant,
    ) -> Option<Vec<bool>> {
        let mut command = self.zenity();

        command
            .args(["--list", "--checklist", "--separator=|", "--print-column=2"])
            .arg(format!("--timeout={}", seconds_left(deadline)))
            .args(options)
            // The list dialog parses its text as Pango markup after g_strcompress.
            .arg(format!(
                "--text={}",
                text.replace('\\', "\\\\")
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            ))
            .args([
                "--column=Start",
                "--column=Repository",
                "--column=New",
                "--column=Brief",
            ]);

        for row in rows {
            command.arg("TRUE").args(row);
        }

        let (status, out) = self.run(command, deadline)?;

        if !status.success() {
            return None;
        }

        let out = String::from_utf8(out).ok()?;
        let mut picked = vec![false; rows.len()];

        // zenity ends every answer with a newline, so one without was cut off.
        if !out.is_empty() {
            for token in out.strip_suffix('\n')?.split('|') {
                picked[rows.iter().position(|row| row[0] == token)?] = true;
            }
        }

        Some(picked)
    }

    fn run(&self, mut command: Command, deadline: Instant) -> Option<(ExitStatus, Vec<u8>)> {
        if !has_display() {
            return None;
        }

        wait(
            &mut command,
            deadline + Duration::from_secs(10),
            OUTPUT_LIMIT,
        )
    }
}

fn has_display() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|name| env::var_os(name).is_some_and(|value| !value.is_empty()))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::sync::Once;
    use std::time::Instant;

    use test_support::Zenity;

    use super::*;

    const ROWS: [[&str; 3]; 2] = [["/r/a", "new", "alpha"], ["/r/b", "", "beta"]];

    pub(crate) fn zenity(name: &str) -> Zenity {
        static DISPLAY: Once = Once::new();

        // SAFETY: the Once holds every test that uses this helper until the write ends, and no other
        // test in this binary reads the environment, so nothing reads it concurrently.
        DISPLAY.call_once(|| unsafe {
            env::set_var("DISPLAY", ":test");
            // Which no program that a prompt starts may get.
            env::set_var("LD_LIBRARY_PATH", "/none");
        });

        let base = env::current_exe()
            .unwrap()
            .with_file_name(format!("prompt-{name}"));

        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        Zenity::install(&base)
    }

    // Rounded as the prompt rounds it, so only the time the test itself spent can lower it.
    pub(crate) fn assert_left(seconds: &str, timeout: u32, since: Instant) {
        let spent = since.elapsed().as_millis();
        let least = (u128::from(timeout) * 1000).saturating_sub(spent) + 500;
        let least = u32::try_from(least / 1000).unwrap().max(1);
        let left: u32 = seconds.parse().unwrap();

        assert!(
            (least..=timeout).contains(&left),
            "{left} not in {least}..={timeout}"
        );
    }

    #[test]
    fn zenity_starts_in_the_root_without_a_library_path() {
        let z = zenity("clean");
        let shown = z.path().with_file_name("shown");
        let prompt = Prompt::new(z.path(), 5);

        z.set(
            "hook",
            &format!(
                "echo \"$PWD ${{LD_LIBRARY_PATH-unset}}\" >> '{}'",
                shown.display()
            ),
        );

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert!(prompt.pick(&[], "start?", &ROWS, &|| true).is_ok());
        assert_eq!(fs::read_to_string(shown).unwrap(), "/ unset\n/ unset\n");
    }

    #[test]
    fn a_dialog_shows_a_whole_question_of_at_most_35_lines() {
        let z = zenity("whole");
        let prompt = Prompt::new(z.path(), 5);
        let deadline = Instant::now() + Duration::from_secs(5);
        let (fits, tall) = (vec!["row"; 35].join("\n"), vec!["row"; 36].join("\n"));

        assert_eq!(
            prompt.ask_whole(deadline, &["--title=T"], &tall, &|| true),
            Answer::NoTerminal
        );
        assert!(z.args().is_empty());
        assert!(!prompt.is_open());

        assert_eq!(
            prompt.ask_whole(deadline, &["--title=T"], &fits, &|| true),
            Answer::Allowed
        );
        assert_eq!(
            prompt.ask_until(deadline, &["--title=T"], &tall, &|| true),
            Answer::Allowed
        );
        assert_eq!(z.prompts(), [fits, tall]);
    }

    #[test]
    fn pick_starts_every_row_by_default() {
        let z = zenity("default");
        let start = Instant::now();

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&["--title=T"], "start?", &ROWS, &|| true),
            Ok(vec![true, true])
        );

        let args = z.args();

        assert_left(args[4].strip_prefix("--timeout=").unwrap(), 5, start);
        assert_eq!(
            args,
            [
                "--list",
                "--checklist",
                "--separator=|",
                "--print-column=2",
                &args[4],
                "--title=T",
                "--text=start?",
                "--column=Start",
                "--column=Repository",
                "--column=New",
                "--column=Brief",
                "TRUE",
                "/r/a",
                "new",
                "alpha",
                "TRUE",
                "/r/b",
                "",
                "beta",
            ]
        );
    }

    #[test]
    fn pick_follows_the_selection() {
        let z = zenity("selection");

        z.set("selection", "/r/b\n");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], "start?", &ROWS, &|| true),
            Ok(vec![false, true])
        );
    }

    #[test]
    fn pick_denies_a_token_that_is_no_row_path() {
        let z = zenity("stranger");

        z.set("selection", "/r/b|/r/c\n");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], "start?", &ROWS, &|| true),
            Err(Answer::Denied)
        );
    }

    #[test]
    fn pick_refuses_a_cell_that_starts_with_a_dash() {
        let z = zenity("dash");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], "start?", &[["/r/a", "", "-x"]], &|| true),
            Err(Answer::Denied)
        );
        assert!(z.args().is_empty());
    }

    #[test]
    fn pick_escapes_markup_in_the_text() {
        let z = zenity("markup");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], r"start <slug> & a\b?", &ROWS, &|| true),
            Ok(vec![true, true])
        );
        assert!(
            z.args()
                .contains(&r"--text=start &lt;slug&gt; &amp; a\\b?".to_string())
        );
    }

    #[test]
    fn pick_takes_an_empty_answer_as_nothing_selected() {
        let z = zenity("empty");

        z.set("selection", "");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], "start?", &ROWS, &|| true),
            Ok(vec![false, false])
        );
    }

    #[test]
    fn pick_denies_an_answer_without_its_newline() {
        let z = zenity("cut");

        z.set("selection", "/r/a");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], "start?", &ROWS, &|| true),
            Err(Answer::Denied)
        );
    }

    #[test]
    fn pick_denies_a_selection_printed_on_zenity_timeout() {
        let z = zenity("expired");

        z.set("answer", "5");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], "start?", &ROWS, &|| true),
            Err(Answer::Denied)
        );
    }

    #[test]
    fn pick_denies_on_cancel() {
        let z = zenity("cancel");

        z.set("answer", "1");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(&[], "start?", &ROWS, &|| true),
            Err(Answer::Denied)
        );
    }

    #[test]
    fn pick_refuses_a_path_with_a_separator_or_newline() {
        let z = zenity("separator");
        let prompt = Prompt::new(z.path(), 5);

        for path in ["/r/a|/r/b", "/r/a\n/r/b"] {
            assert_eq!(
                prompt.pick(&[], "start?", &[[path, "", "alpha"]], &|| true),
                Err(Answer::Denied)
            );
        }
        assert!(z.args().is_empty());
    }

    #[test]
    fn pick_refuses_a_repeated_path() {
        let z = zenity("repeated");

        assert_eq!(
            Prompt::new(z.path(), 5).pick(
                &[],
                "start?",
                &[["/r/a", "", "alpha"], ["/r/a", "", "beta"]],
                &|| true
            ),
            Err(Answer::Denied)
        );
        assert!(z.args().is_empty());
    }

    #[test]
    fn pick_denies_on_timeout() {
        let z = zenity("timeout");
        let prompt = Prompt::new(z.path(), 0);

        z.hold_prompt();

        assert_eq!(
            prompt.pick(&[], "start?", &ROWS, &|| true),
            Err(Answer::Denied)
        );
        assert!(z.entered());
        assert!(!prompt.is_open());
    }
}
