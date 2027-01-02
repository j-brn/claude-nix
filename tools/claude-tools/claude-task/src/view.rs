//! The meta session's view window, which attaches to a session, and its panel pane.

use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};
use std::{env, io, thread};

use clap::Args;
use host_service::{json_string, task};

use crate::files::{env_dir, held, run_dir};
use crate::request::check_task;
use crate::status::capped;
use crate::tmux::{task_socket, tmux_output};

const PANEL_INTERVAL: Duration = Duration::from_secs(1);
const PANEL_STALE: Duration = Duration::from_secs(10);
const PANEL_PROBE_AFTER: Duration = Duration::from_secs(20);
const PANEL_HINT: &str = "F10 hide · F12 next session";
const PANEL_STEP: Duration = Duration::from_millis(250);
// In steps: two seconds at the text's start before it moves.
const PANEL_PAUSE: usize = 8;
const PANEL_GAP: &str = "   ";
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const ORANGE: &str = "\x1b[38;5;208m";

#[derive(Args)]
pub(crate) struct View {
    #[arg(long)]
    tmux: PathBuf,
    task: String,
    /// The session slug of the session to show.
    session: String,
}

#[derive(Args)]
pub(crate) struct Panel {
    /// The tmux client that asks the meta session's server for the pane's size.
    #[arg(long)]
    tmux: PathBuf,
    task: String,
}

pub(crate) fn view(args: View) -> Result<(), String> {
    check_task(&args.task)?;

    if !task::is_session(args.session.as_bytes()) {
        return Err(format!("invalid session {}", json_string(&args.session)));
    }

    let sock = task_socket(&env_dir("XDG_RUNTIME_DIR")?, &args.task);

    // tmux scrolls a dead pane up one line for its status, which would hide an error on row 0;
    // the newline only keeps that line off the message, so a failed write costs nothing.
    let _ = io::stdout().write_all(b"\n");
    // The window runs inside the meta session, and tmux refuses to nest while `TMUX` is set. The
    // program of the copy key reaches the terminal through that server and finds it by the other name.
    let error = Command::new(&args.tmux)
        .arg("-N")
        .arg("-S")
        .arg(sock)
        .args(["attach", "-t", &format!("={}", args.session)])
        .env_remove("TMUX")
        .env_remove("CLAUDE_COPY_TMUX")
        .envs(env::var_os("TMUX").map(|outer| ("CLAUDE_COPY_TMUX", outer)))
        .exec();

    Err(format!("{}: {error}", args.tmux.display()))
}

// The panel ends once `@panel` does not name its pane, or once the launcher is gone, since nothing
// writes its text any more.
pub(crate) fn show_panel(args: Panel) -> Result<(), String> {
    check_task(&args.task)?;

    let pane = env::var_os("TMUX_PANE")
        .filter(|pane| !pane.is_empty())
        .ok_or("TMUX_PANE is not set")?;
    let file = run_dir(&env_dir("XDG_RUNTIME_DIR")?, &args.task).join("panel");
    let lock = env_dir("HOME")?
        .join(task::ROOT)
        .join(format!("{}.state/lock", args.task));
    let started = Instant::now();
    let first = panel_text(&file).map(|(_, modified)| modified);
    let mut written = false;
    let mut shown = (0, 0, String::new());
    let mut read = None;
    let (mut width, mut height, mut text, mut stale) = (0, 0, None, false);
    let mut out = io::stdout().lock();
    let mut show = |text: &str| {
        out.write_all(text.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|e| format!("stdout: {e}"))
    };

    // On the alternate screen the meta session's wheel binding passes the wheel on instead of
    // scrolling the pane.
    show("\x1b[?1049h")?;

    loop {
        let running = started.elapsed();

        // Scrolling text draws every step, but the file, the lock and the size are read once a
        // second.
        if read != Some(running.as_secs()) {
            read = Some(running.as_secs());

            let Some(size) = pane_size(&args.tmux, &pane) else {
                break;
            };

            (width, height) = size;
            text = panel_text(&file);

            let modified = text.as_ref().map(|(_, modified)| *modified);

            // The start opens the pane before its launcher takes the lock, which a probe in that
            // moment would make fail; the start may take two tmux or socket waits of 5 s before it.
            written |= modified != first;

            if probes_lock(written, started.elapsed()) && !held(&lock) {
                break;
            }

            stale = modified
                .is_some_and(|modified| modified.elapsed().is_ok_and(|age| age >= PANEL_STALE));
        }

        let (screen, scrolls) = panel_screen(
            text.as_ref().map_or(&[], |(text, _)| text),
            width,
            height,
            stale,
            (running.as_millis() / PANEL_STEP.as_millis()) as usize,
        );

        if redraws(&mut shown, (width, height, screen)) {
            show(&shown.2)?;
        }

        // Sleeping to the next boundary keeps every step one column, however long a read took.
        let every = if scrolls { PANEL_STEP } else { PANEL_INTERVAL }.as_millis();

        thread::sleep(Duration::from_millis(
            (every - started.elapsed().as_millis() % every) as u64,
        ));
    }

    show("\x1b[?1049l")
}

fn panel_text(path: &Path) -> Option<(Vec<u8>, SystemTime)> {
    let file = host_service::open_regular(path).ok()?;
    let modified = file.metadata().ok()?.modified().ok()?;

    Some((capped(file)?, modified))
}

fn probes_lock(written: bool, running: Duration) -> bool {
    written || running >= PANEL_PROBE_AFTER
}

// None when `@panel` does not name `pane`.
fn pane_size(tmux: &Path, pane: &OsStr) -> Option<(usize, usize)> {
    let out = tmux_output(
        Command::new(tmux)
            .args(["display-message", "-p", "-t"])
            .arg(pane)
            .arg("#{==:#{pane_id},#{@panel}} #{pane_width} #{pane_height}"),
        64,
    )?;
    let (width, height) = out.trim_end().strip_prefix("1 ")?.split_once(' ')?;

    Some((width.parse().ok()?, height.parse().ok()?))
}

// A resize can leave the pane's cells cut or moved, so a new size draws even the same text.
fn redraws(shown: &mut (usize, usize, String), next: (usize, usize, String)) -> bool {
    let changed = *shown != next;

    *shown = next;
    changed
}

// The file comes from a jail, so its bytes are filtered before its tags are read, and every
// escape sequence and non-ASCII character on the screen is a constant of this file.
fn panel_screen(
    text: &[u8],
    width: usize,
    height: usize,
    stale: bool,
    step: usize,
) -> (String, bool) {
    let text: String = text
        .iter()
        .filter(|&&byte| byte == b'\n' || (b' '..=b'~').contains(&byte))
        .map(|&byte| char::from(byte))
        .collect();
    let tree = if height > 1 { height - 1 } else { height };
    let mut rows: Vec<PanelRow> = text.lines().filter_map(panel_row).take(tree).collect();

    if stale && tree > 0 {
        rows.truncate(tree - 1);
        rows.push((None, vec![(YELLOW, "stale".into())]));
    }

    if height > 1 {
        rows.resize(tree, (None, Vec::new()));
        rows.push((None, vec![(DIM, PANEL_HINT.into())]));
    }

    let (rows, scrolls): (Vec<String>, Vec<bool>) = rows
        .into_iter()
        .map(|(start, row)| styled(row, start, width, step))
        .unzip();

    (
        format!("\x1b[H\x1b[J{}", rows.join("\r\n")),
        scrolls.contains(&true),
    )
}

// The column where the row's text starts after its tree connectors and status glyph, or none
// for a row that never scrolls, and the row's styled parts.
type PanelRow = (Option<usize>, Vec<(&'static str, String)>);

fn panel_row(line: &str) -> Option<PanelRow> {
    let (tag, rest) = line.split_once('|').unwrap_or((line, ""));
    let branch = if tag.ends_with('l') {
        "└─ "
    } else {
        "├─ "
    };
    let spine = if tag.ends_with('c') { "│" } else { " " };

    Some(match tag {
        "H-" | "Hv" => header_row(rest, tag == "Hv")?,
        "N-" | "Nc" => (Some(2), vec![("", format!("{spine} ")), (DIM, rest.into())]),
        "P-" | "Pl" => package_row(rest, branch)?,
        "A-" | "Ac" => {
            let text = match rest.split_once('|') {
                Some((kind, description)) => format!("⎿ {kind}  {description}"),
                None => format!("⎿ +{}", rest.parse::<usize>().ok()?),
            };

            (Some(5), vec![("", format!("{spine}  ")), (DIM, text)])
        }
        "D-" | "Dl" => (
            Some(3),
            vec![(
                "",
                format!(
                    "{branch}decision-{} waits for meta",
                    rest.parse::<u16>().ok()?
                ),
            )],
        ),
        "S-" => (None, Vec::new()),
        "Sc" => (None, vec![("", "│".into())]),
        "Cl" => (None, vec![("", "└─ ".into()), (DIM, "…".into())]),
        _ => return None,
    })
}

fn header_row(rest: &str, viewed: bool) -> Option<PanelRow> {
    let mut fields = rest.splitn(4, '|');
    let (word, done, total, name) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    let (color, glyph) = match word {
        "working" | "busy" | "view" => (ORANGE, "●"),
        "waiting" | "prompt" | "dialog?" => (YELLOW, "●"),
        "done" => (GREEN, "✓"),
        "exited" | "not launched" | "parked" | "planned" => (DIM, "○"),
        _ => ("", "●"),
    };
    let mut text = format!(" {name}");

    if !word.is_empty() {
        text.push_str(&format!("  {word}"));
    }
    if let (Ok(done), Ok(total)) = (done.parse::<usize>(), total.parse::<usize>()) {
        text.push_str(&format!(" · {done}/{total}"));
    }

    Some((
        Some(2),
        vec![
            (color, glyph.into()),
            (if viewed { BOLD } else { "" }, text),
        ],
    ))
}

fn package_row(rest: &str, branch: &str) -> Option<PanelRow> {
    let mut fields = rest.splitn(3, '|');
    let (state, name, title) = (fields.next()?, fields.next()?, fields.next()?);
    let ((color, glyph), word) = match state {
        "done" => ((GREEN, "✓"), ""),
        "working" => ((ORANGE, "●"), ""),
        "planned" => ((DIM, "○"), ""),
        "waiting" => ((YELLOW, "●"), " waiting"),
        "parked" => ((DIM, "●"), " parked"),
        _ => return None,
    };
    let gap = if name.is_empty() || title.is_empty() {
        ""
    } else {
        "  "
    };

    Some((
        Some(5),
        vec![
            ("", branch.into()),
            (color, glyph.into()),
            ("", format!(" {name}{word}{gap}")),
            (DIM, title.into()),
        ],
    ))
}

// Characters count as columns: the text is ASCII and every glyph is one column wide. The second
// value says whether a row too wide for the pane loops its text from `start` on, or is cut.
fn styled(
    row: Vec<(&str, String)>,
    start: Option<usize>,
    width: usize,
    step: usize,
) -> (String, bool) {
    let mut cells: Vec<(&str, char)> = row
        .iter()
        .flat_map(|(style, text)| text.chars().map(move |c| (*style, c)))
        .collect();
    let cut = cells.len() > width;
    let looped = start.filter(|&start| cut && start < width);

    if let Some(start) = looped {
        let mut text = cells.split_off(start);

        text.extend(PANEL_GAP.chars().map(|c| ("", c)));

        let shift = (step % (PANEL_PAUSE + text.len() - 1)).saturating_sub(PANEL_PAUSE - 1);

        cells.extend(text.iter().copied().cycle().skip(shift).take(width - start));
    } else if cut {
        cells.truncate(width.saturating_sub(1));
        if width > 0 {
            cells.push(("", '…'));
        }
    }

    let mut line = String::new();

    for part in cells.chunk_by(|a, b| a.0 == b.0) {
        line.push_str(part[0].0);
        line.extend(part.iter().map(|&(_, c)| c));
        if !part[0].0.is_empty() {
            line.push_str(RESET);
        }
    }

    if !line.ends_with(RESET) {
        line.push_str(RESET);
    }

    (line, looped.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    // A panel opened after its launcher died sees no file change, so its run time decides.
    #[test]
    fn the_panel_probes_the_lock_after_a_change_or_once_it_ran_long_enough() {
        assert!(!probes_lock(false, Duration::ZERO));
        assert!(!probes_lock(
            false,
            PANEL_PROBE_AFTER - Duration::from_millis(1)
        ));
        assert!(probes_lock(false, PANEL_PROBE_AFTER));
        assert!(probes_lock(true, Duration::ZERO));
    }

    const ESCAPES: [&str; 8] = ["\x1b[H", "\x1b[J", RESET, BOLD, DIM, GREEN, YELLOW, ORANGE];
    const GLYPHS: &str = "●✓○⎿│├└─…·";

    fn panel_rows(text: &str, width: usize, height: usize, stale: bool) -> Vec<String> {
        panel_rows_at(text, width, height, stale, 0)
    }

    fn panel_rows_at(
        text: &str,
        width: usize,
        height: usize,
        stale: bool,
        step: usize,
    ) -> Vec<String> {
        let (screen, _) = panel_screen(text.as_bytes(), width, height, stale, step);

        screen
            .strip_prefix("\x1b[H\x1b[J")
            .unwrap()
            .split("\r\n")
            .map(String::from)
            .collect()
    }

    fn visible(row: &str) -> String {
        ESCAPES
            .iter()
            .fold(row.to_owned(), |row, escape| row.replace(escape, ""))
    }

    #[test]
    fn a_byte_of_the_panel_file_never_reaches_the_screen_as_a_sequence_or_a_glyph() {
        let rows = [
            "Hv|working|1|3|app",
            "Hv||||meta  name",
            "P-|done||done: A-1 A-2",
            "Nc|task-1218-1302",
            "Pl|waiting|A-1|title",
            "Ac|editor|job",
            "A-|7",
            "Dl|4",
            "Sc",
            "Cl",
        ];

        for row in rows {
            for at in 0..row.len() {
                for byte in 0..=u8::MAX {
                    let mut line = row.as_bytes().to_vec();

                    line[at] = byte;
                    line.push(b'\n');

                    for (width, step) in [(12, 0), (12, 8), (12, 13), (12, 40), (80, 0)] {
                        let (screen, _) = panel_screen(&line, width, 3, false, step);

                        assert!(
                            screen.match_indices('\x1b').all(|(at, _)| ESCAPES
                                .iter()
                                .any(|escape| screen[at..].starts_with(escape))),
                            "{screen:?}"
                        );
                        assert!(
                            screen.chars().all(|c| matches!(c, '\x1b' | '\r' | '\n')
                                || (' '..='~').contains(&c)
                                || GLYPHS.contains(c)),
                            "{screen:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_panel_draws_its_rows_as_a_tree() {
        let text = "Hv||||meta  sidebar-look\nNc|task-1218-1302\nAc|scout|Locate panel code\nSc\n\
                    H-|working|1|3|claude-nix\nP-|done|render|Styled renderer\n\
                    P-|working|resize|Resize handling\nAc|engineer|Build the hook\n\
                    P-|planned|docs|README, meta.md\nDl|2\nS-\n\
                    H-|waiting|||app\nAc|editor|job 1\nAc|3\nP-|done||done: A-1 A-2\n\
                    P-|waiting|A-3|\nPl|parked|A-4|Later\nS-\n\
                    H-|exited|||lib\nCl\n";

        assert_eq!(
            panel_rows(text, 40, 22, false)
                .iter()
                .map(|row| visible(row))
                .collect::<Vec<_>>(),
            [
                "● meta  sidebar-look",
                "│ task-1218-1302",
                "│  ⎿ scout  Locate panel code",
                "│",
                "● claude-nix  working · 1/3",
                "├─ ✓ render  Styled renderer",
                "├─ ● resize  Resize handling",
                "│  ⎿ engineer  Build the hook",
                "├─ ○ docs  README, meta.md",
                "└─ decision-2 waits for meta",
                "",
                "● app  waiting",
                "│  ⎿ editor  job 1",
                "│  ⎿ +3",
                "├─ ✓ done: A-1 A-2",
                "├─ ● A-3 waiting",
                "└─ ● A-4 parked  Later",
                "",
                "○ lib  exited",
                "└─ …",
                "",
                "F10 hide · F12 next session",
            ]
        );
    }

    #[test]
    fn the_panel_styles_rows_with_its_own_sequences() {
        let rows = panel_rows(
            "Hv|working|1|3|app\nH-|working|||lib\nP-|done||done: A-1\nA-|editor|job\nDl|2\nCl\n",
            40,
            7,
            false,
        );

        assert_eq!(
            rows,
            [
                format!("{ORANGE}●{RESET}{BOLD} app  working · 1/3{RESET}"),
                format!("{ORANGE}●{RESET} lib  working{RESET}"),
                format!("├─ {GREEN}✓{RESET} {DIM}done: A-1{RESET}"),
                format!("   {DIM}⎿ editor  job{RESET}"),
                format!("└─ decision-2 waits for meta{RESET}"),
                format!("└─ {DIM}…{RESET}"),
                format!("{DIM}{PANEL_HINT}{RESET}"),
            ]
        );

        for (word, color, glyph) in [
            ("working", ORANGE, "●"),
            ("waiting", YELLOW, "●"),
            ("prompt", YELLOW, "●"),
            ("dialog?", YELLOW, "●"),
            ("busy", ORANGE, "●"),
            ("view", ORANGE, "●"),
            ("done", GREEN, "✓"),
            ("exited", DIM, "○"),
            ("not launched", DIM, "○"),
            ("parked", DIM, "○"),
            ("planned", DIM, "○"),
        ] {
            assert_eq!(
                panel_rows(&format!("H-|{word}|||app\n"), 40, 1, false),
                [format!("{color}{glyph}{RESET} app  {word}{RESET}")]
            );
        }
        assert_eq!(
            panel_rows("H-|running|||app\n", 40, 1, false),
            [format!("● app  running{RESET}")]
        );

        for (state, color, glyph, word) in [
            ("done", GREEN, "✓", ""),
            ("working", ORANGE, "●", ""),
            ("planned", DIM, "○", ""),
            ("waiting", YELLOW, "●", " waiting"),
            ("parked", DIM, "●", " parked"),
        ] {
            assert_eq!(
                panel_rows(&format!("P-|{state}|A-1|t\n"), 40, 1, false),
                [format!("├─ {color}{glyph}{RESET} A-1{word}  {DIM}t{RESET}")]
            );
        }
    }

    #[test]
    fn the_panel_drops_rows_it_does_not_know() {
        let text =
            "X-|a\nH|meta\nhv||||x\nHx||||y\nH-|a\nP-|gone|A-1|t\nD-|x\nA-|x3\nC-\nH-||||meta\n";

        assert_eq!(panel_rows(text, 40, 1, false), [format!("● meta{RESET}")]);
    }

    #[test]
    fn the_panel_keeps_rows_within_the_pane_width() {
        let text = "Hv|working|1|3|claude-nix\nPl|done|A-1|Styled renderer\n";

        for width in 0..30 {
            for step in 0..40 {
                for row in panel_rows_at(text, width, 3, false, step) {
                    assert!(visible(&row).chars().count() <= width, "{width}: {row:?}");
                    assert!(row.ends_with(RESET), "{row:?}");
                }
            }
        }
        assert_eq!(
            panel_rows(text, 8, 3, false),
            [
                format!("{ORANGE}●{RESET}{BOLD} claude{RESET}"),
                format!("└─ {GREEN}✓{RESET} A-1{RESET}"),
                format!("{DIM}F10 hid{RESET}…{RESET}"),
            ]
        );
        for step in 0..40 {
            assert_eq!(
                panel_rows_at(text, 1, 3, false, step)
                    .iter()
                    .map(|row| visible(row))
                    .collect::<Vec<_>>(),
                ["…"; 3]
            );
            assert_eq!(panel_rows_at(text, 0, 3, false, step), [RESET; 3]);
        }
        let narrow = "P-|working|A-1|A very long task title\n";
        let cut = panel_rows_at(narrow, 5, 1, false, 0);
        assert_eq!(panel_rows_at(narrow, 5, 1, false, 20), cut);
        assert_eq!(visible(&cut[0]), "├─ ●…");
    }

    #[test]
    fn rows_that_fit_never_move() {
        let text = "Hv||||meta  sidebar-look\nNc|task-1218-1302\nAc|scout|Locate panel code\nSc\n\
                    H-|working|1|3|claude-nix\nP-|done|render|Styled renderer\nDl|2\nS-\n\
                    H-|exited|||lib\nCl\n";
        let (first, scrolls) = panel_screen(text.as_bytes(), 40, 12, true, 0);

        assert!(!scrolls);
        for step in 0..100 {
            assert_eq!(
                panel_screen(text.as_bytes(), 40, 12, true, step),
                (first.clone(), false)
            );
        }
    }

    #[test]
    fn a_long_row_pauses_at_its_start_then_loops_its_text() {
        let text = "Pl|done|A-1|Styled renderer\n";
        let shown = |step| visible(&panel_rows_at(text, 12, 1, false, step)[0]);

        assert!(panel_screen(text.as_bytes(), 12, 1, false, 0).1);
        assert_eq!(
            panel_rows(text, 12, 1, false),
            [format!("└─ {GREEN}✓{RESET} A-1  {DIM}St{RESET}")]
        );
        for step in 0..8 {
            assert_eq!(shown(step), "└─ ✓ A-1  St");
        }
        assert_eq!(shown(8), "└─ ✓ -1  Sty");
        assert_eq!(shown(9), "└─ ✓ 1  Styl");
        assert_eq!(
            panel_rows_at(text, 12, 1, false, 21),
            [format!("└─ {GREEN}✓{RESET} {DIM}nderer{RESET} {RESET}")]
        );
        assert_eq!(shown(29), "└─ ✓  A-1  S");
        for step in 7..29 {
            let (now, next) = (shown(step), shown(step + 1));

            assert_eq!(
                now.chars().skip(6).collect::<String>(),
                next.chars().skip(5).take(6).collect::<String>()
            );
        }
        // Twenty text columns and a gap of three come around after eight steps of pause and 22
        // of movement.
        for step in 0..60 {
            assert_eq!(shown(step), shown(step + 30), "{step}");
        }
    }

    #[test]
    fn the_tree_and_the_glyph_stay_while_the_text_moves() {
        for (text, width, prefix) in [
            ("Hv|working|1|3|claude-nix\n", 8, "● "),
            ("Nc|task-1218-1302\n", 6, "│ "),
            ("P-|working|resize|Resize handling\n", 10, "├─ ● "),
            ("Ac|engineer|Build the hook\n", 10, "│  ⎿ "),
            ("Dl|65535\n", 10, "└─ "),
        ] {
            let rows: Vec<String> = (0..60)
                .map(|step| visible(&panel_rows_at(text, width, 1, false, step)[0]))
                .collect();

            assert!(rows.iter().any(|row| *row != rows[0]), "{text}");
            for row in rows {
                assert!(row.starts_with(prefix), "{row:?}");
                assert_eq!(row.chars().count(), width, "{row:?}");
            }
        }
    }

    #[test]
    fn the_hint_stale_and_the_cut_tree_never_move() {
        let text = "Hv|working|1|3|claude-nix\nCl\n";

        for step in 0..60 {
            assert_eq!(
                panel_rows_at(text, 3, 4, true, step)[1..],
                [
                    format!("└─…{RESET}"),
                    format!("{YELLOW}st{RESET}…{RESET}"),
                    format!("{DIM}F1{RESET}…{RESET}"),
                ]
            );
        }
    }

    #[test]
    fn the_panel_draws_again_when_its_pane_changes_size() {
        let (screen, _) = panel_screen(b"H-||||meta\n", 20, 1, false, 0);
        let mut shown = (0, 0, String::new());

        assert!(redraws(&mut shown, (20, 1, screen.clone())));
        assert!(!redraws(&mut shown, (20, 1, screen.clone())));
        assert_eq!(panel_screen(b"H-||||meta\n", 30, 1, false, 0).0, screen);
        assert!(redraws(&mut shown, (30, 1, screen.clone())));
        assert!(redraws(&mut shown, (30, 2, screen)));
    }

    #[test]
    fn the_hint_and_stale_take_the_last_rows() {
        let text = "H-||||meta\nSc\nH-|done|||app\n";
        let stale = &format!("{YELLOW}stale{RESET}")[..];
        let hint = &format!("{DIM}{PANEL_HINT}{RESET}")[..];
        let meta = &format!("● meta{RESET}")[..];

        assert_eq!(
            panel_screen(text.as_bytes(), 40, 0, true, 0).0,
            "\x1b[H\x1b[J"
        );
        assert_eq!(panel_rows(text, 40, 1, false), [meta]);
        assert_eq!(panel_rows(text, 40, 1, true), [stale]);
        assert_eq!(panel_rows(text, 40, 2, false), [meta, hint]);
        assert_eq!(panel_rows(text, 40, 3, true), [meta, stale, hint]);
        assert_eq!(
            panel_rows("H-||||meta\n", 40, 4, true),
            [meta, stale, RESET, hint]
        );
    }
}
