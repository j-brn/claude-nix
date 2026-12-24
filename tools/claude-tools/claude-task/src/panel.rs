//! The meta session's panel: the readers of the files sessions write for it, which come from
//! jails and so are capped and filtered, and the tree the launcher draws from them.

use std::path::Path;

use host_service::task;
use nix::dir::Dir;
use nix::fcntl::OFlag;
use nix::sys::stat::Mode;

use crate::request::is_name;
use crate::status::capped;

const MAX_TITLES: usize = 256;
const MAX_AGENTS: usize = 64;
const MAX_TEXT: usize = 40;
const MAX_ENTRIES: usize = 512;
const MAX_OPEN: usize = 8;
const SHOWN_AGENTS: usize = 6;

/// A line of the task's `packages`: a package of the plan and its title.
pub(crate) struct Title {
    pub(crate) session: String,
    pub(crate) package: String,
    pub(crate) title: String,
}

/// A running subagent.
#[derive(Clone)]
pub(crate) struct Agent {
    pub(crate) kind: String,
    pub(crate) description: String,
}

/// What the tree shows of one session.
pub(crate) struct Session<'a> {
    pub(crate) name: &'a str,
    pub(crate) marked: bool,
    pub(crate) word: &'static str,
    pub(crate) counts: Option<(usize, usize)>,
    /// The packages of its `status.md`, in their order there.
    pub(crate) packages: &'a [(String, &'static str)],
    pub(crate) agents: Vec<Agent>,
    /// The numbers of its open decisions.
    pub(crate) open: Vec<u16>,
}

/// The lines of `<session> | <package> | <title>` in `path` whose session and package names
/// pass their patterns.
pub(crate) fn titles(path: &Path) -> Vec<Title> {
    lines(path, MAX_TITLES)
        .iter()
        .filter_map(|line| {
            let mut fields = line.splitn(3, |&b| b == b'|');
            let session = fields.next()?.trim_ascii();
            let package = fields.next()?.trim_ascii();
            let title = fields.next()?;

            if !task::is_session(session) || !is_name(package, b"._-") {
                return None;
            }

            Some(Title {
                session: str::from_utf8(session).ok()?.into(),
                package: str::from_utf8(package).ok()?.into(),
                title: text(title),
            })
        })
        .collect()
}

/// The lines of `<type> | <description>` in `path` whose type passes its pattern; none when
/// the file is missing.
pub(crate) fn agents(path: &Path) -> Vec<Agent> {
    lines(path, MAX_AGENTS)
        .iter()
        .filter_map(|line| {
            let mut fields = line.splitn(2, |&b| b == b'|');
            let kind = fields.next()?.trim_ascii();
            let description = fields.next()?;

            if !is_name(kind, b"._:-") {
                return None;
            }

            Some(Agent {
                kind: str::from_utf8(kind).ok()?.into(),
                description: text(description),
            })
        })
        .collect()
}

/// The numbers `<n>` of the files `decision-<n>.md` in `out` that have no `answer-<n>.md` in
/// `answers`, in numeric order; only the names are read.
pub(crate) fn open_decisions(out: &Path, answers: &Path) -> Vec<u16> {
    let answered = numbers(answers, "answer-");
    let mut open = numbers(out, "decision-");

    open.retain(|n| !answered.contains(n));
    open.sort_unstable();
    open.dedup();
    open.truncate(MAX_OPEN);
    open
}

/// The panel's text: one row per line, `<tag>|<field>|...`, with any text from a jail in the
/// last field. The tag is the row's kind, `H` a header, `N` a note, `P` a package, `A` an
/// agent, `D` a decision, `S` a spacer and `C` the cut, and a flag, `v` the viewed header, `l`
/// the last row below a header, `c` a row whose header has rows below it, or `-`. The rows are
/// `meta`, with the task's name and the id below it when `named` gives both, and its agents,
/// then per session its header, its packages in the order of `titles` and then of its
/// `status.md`, its agents and its open decisions. When the tree is longer than `height`, done
/// packages fold into one row per session and what still does not fit is cut.
pub(crate) fn tree(
    meta_marked: bool,
    named: Option<(&str, &str)>,
    meta_agents: &[Agent],
    sessions: &[Session],
    titles: &[Title],
    height: Option<usize>,
) -> String {
    let mut lines = rows(meta_marked, named, meta_agents, sessions, titles, false);

    if let Some(height) = height
        && lines.len() > height
    {
        lines = rows(meta_marked, named, meta_agents, sessions, titles, true);

        if lines.len() > height {
            lines.truncate(height.saturating_sub(1));
            lines.push("Cl".into());
        }
    }

    lines.iter().map(|line| format!("{line}\n")).collect()
}

fn rows(
    meta_marked: bool,
    named: Option<(&str, &str)>,
    meta_agents: &[Agent],
    sessions: &[Session],
    titles: &[Title],
    fold: bool,
) -> Vec<String> {
    let mut lines = vec![format!("H{}||||meta", viewed(meta_marked))];

    // The panel is narrow, so the id gets a row of its own.
    if let Some((name, id)) = named {
        lines[0] = format!("{}  {name}", lines[0]);
        lines.push(format!("N{}|{id}", spine(sessions.len())));
    }

    agent_rows(&mut lines, meta_agents, spine(sessions.len()));

    for (index, session) in sessions.iter().enumerate() {
        lines.push(if index == 0 { "Sc" } else { "S-" }.into());
        lines.extend(session_rows(session, titles, fold));
    }

    lines
}

fn session_rows(session: &Session, titles: &[Title], fold: bool) -> Vec<String> {
    let state = |name: &str| {
        session
            .packages
            .iter()
            .find(|(package, _)| package == name)
            .map_or("planned", |(_, state)| *state)
    };
    let planned = titles.iter().filter(|title| title.session == session.name);
    let packages: Vec<(&str, &str, &str)> = planned
        .clone()
        .map(|title| (&*title.package, state(&title.package), &*title.title))
        .chain(
            session
                .packages
                .iter()
                .filter(|(name, _)| !planned.clone().any(|title| title.package == *name))
                .map(|(name, state)| (&**name, *state, "")),
        )
        .collect();
    let working = packages.iter().filter(|(_, state, _)| *state == "working");
    let below_package = working.count() == 1;
    let done: Vec<&str> = packages
        .iter()
        .filter(|(_, state, _)| fold && *state == "done")
        .map(|(name, _, _)| *name)
        .collect();
    let mut left = usize::from(!done.is_empty()) + packages.len() - done.len() + session.open.len();
    let counts = session
        .counts
        .map_or("|".into(), |(done, total)| format!("{done}|{total}"));

    let mut lines = vec![format!(
        "H{}|{}|{counts}|{}",
        viewed(session.marked),
        session.word,
        session.name
    )];

    if !below_package {
        agent_rows(&mut lines, &session.agents, spine(left));
    }

    if !done.is_empty() {
        lines.push(format!(
            "P{}|done||done: {}",
            branch(&mut left),
            done.join(" ")
        ));
    }

    for (name, state, title) in packages {
        if fold && state == "done" {
            continue;
        }

        lines.push(format!("P{}|{state}|{name}|{title}", branch(&mut left)));

        if below_package && state == "working" {
            agent_rows(&mut lines, &session.agents, spine(left));
        }
    }

    for n in &session.open {
        lines.push(format!("D{}|{n}", branch(&mut left)));
    }

    lines
}

fn viewed(marked: bool) -> char {
    if marked { 'v' } else { '-' }
}

fn spine(below: usize) -> char {
    if below > 0 { 'c' } else { '-' }
}

fn branch(left: &mut usize) -> char {
    *left -= 1;

    if *left == 0 { 'l' } else { '-' }
}

fn agent_rows(lines: &mut Vec<String>, agents: &[Agent], flag: char) {
    lines.extend(
        agents
            .iter()
            .take(SHOWN_AGENTS)
            .map(|agent| format!("A{flag}|{}|{}", agent.kind, agent.description)),
    );

    if agents.len() > SHOWN_AGENTS {
        lines.push(format!("A{flag}|{}", agents.len() - SHOWN_AGENTS));
    }
}

// The file comes from a jail: a symlink, a FIFO or another non-regular file reads as missing.
fn lines(path: &Path, max: usize) -> Vec<Vec<u8>> {
    host_service::open_regular(path)
        .ok()
        .and_then(capped)
        .unwrap_or_default()
        .split(|&b| b == b'\n')
        .take(max)
        .map(<[u8]>::to_vec)
        .collect()
}

/// `bytes` without surrounding whitespace, cut at 40 bytes, with every byte that is not
/// printable ASCII replaced by `?`.
fn text(bytes: &[u8]) -> String {
    bytes
        .trim_ascii()
        .iter()
        .take(MAX_TEXT)
        .map(|&b| {
            if (b' '..=b'~').contains(&b) {
                b as char
            } else {
                '?'
            }
        })
        .collect()
}

// Opened without following a symlink, and only the first entries are looked at, so a jail
// that fills or swaps the directory cannot stall the draw.
fn numbers(dir: &Path, prefix: &str) -> Vec<u16> {
    let Ok(mut dir) = Dir::open(
        dir,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) else {
        return Vec::new();
    };

    dir.iter()
        .take(MAX_ENTRIES)
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let n = entry
                .file_name()
                .to_bytes()
                .strip_prefix(prefix.as_bytes())?
                .strip_suffix(b".md")?;

            if !(1..=4).contains(&n.len()) || !n.iter().all(u8::is_ascii_digit) {
                return None;
            }

            str::from_utf8(n).ok()?.parse().ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(session: &str, package: &str, title: &str) -> Title {
        Title {
            session: session.into(),
            package: package.into(),
            title: title.into(),
        }
    }

    fn agent(kind: &str, description: &str) -> Agent {
        Agent {
            kind: kind.into(),
            description: description.into(),
        }
    }

    fn session<'a>(name: &'a str, packages: &'a [(String, &'static str)]) -> Session<'a> {
        Session {
            name,
            marked: false,
            word: "running",
            counts: None,
            packages,
            agents: Vec::new(),
            open: Vec::new(),
        }
    }

    fn packages(states: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
        states
            .iter()
            .map(|(name, state)| ((*name).into(), *state))
            .collect()
    }

    #[test]
    fn the_tree_lists_sessions_packages_agents_and_decisions() {
        let main = packages(&[
            ("CN-1", "done"),
            ("CN-4", "working"),
            ("CN-5", "waiting"),
            ("CN-9", "parked"),
        ]);
        let titles = [
            title("claude-nix", "CN-1", "Gateway wire test"),
            title("claude-nix", "CN-4", "Launcher presets"),
            title("claude-nix", "CN-5", "Routing table and mod"),
            title("claude-nix", "CN-6", "Not started"),
            title("claude-nix+strip", "ST-1", "Status strip mark"),
        ];
        let sessions = [
            Session {
                word: "working",
                counts: Some((1, 4)),
                agents: vec![
                    agent("editor", "preset env tests"),
                    agent("reviewer", "CN-4 diff"),
                ],
                open: vec![4, 12],
                ..session("claude-nix", &main)
            },
            Session {
                marked: true,
                word: "exited",
                ..session("claude-nix+api", &[])
            },
            Session {
                word: "not launched",
                ..session("claude-nix+strip", &[])
            },
        ];

        assert_eq!(
            tree(
                true,
                None,
                &[agent("scout", "Locate strip code")],
                &sessions,
                &titles,
                None
            ),
            "Hv||||meta\nAc|scout|Locate strip code\nSc\n\
             H-|working|1|4|claude-nix\n\
             P-|done|CN-1|Gateway wire test\n\
             P-|working|CN-4|Launcher presets\n\
             Ac|editor|preset env tests\n\
             Ac|reviewer|CN-4 diff\n\
             P-|waiting|CN-5|Routing table and mod\n\
             P-|planned|CN-6|Not started\n\
             P-|parked|CN-9|\n\
             D-|4\n\
             Dl|12\n\
             S-\n\
             Hv|exited|||claude-nix+api\n\
             S-\n\
             H-|not launched|||claude-nix+strip\n\
             Pl|planned|ST-1|Status strip mark\n"
        );
    }

    #[test]
    fn agents_go_below_the_header_unless_one_package_works() {
        let agents: Vec<Agent> = (1..=8)
            .map(|n| agent("editor", &format!("job {n}")))
            .collect();
        let below_header = "Sc\nH-|running|||app\nAc|editor|job 1\nAc|editor|job 2\n\
                            Ac|editor|job 3\nAc|editor|job 4\nAc|editor|job 5\nAc|editor|job 6\n\
                            Ac|2\n";

        for states in [
            &[("A-1", "waiting"), ("A-2", "done")][..],
            &[("A-1", "working"), ("A-2", "working")],
        ] {
            let packages = packages(states);
            let text = tree(
                false,
                None,
                &[],
                &[Session {
                    agents: agents.clone(),
                    ..session("app", &packages)
                }],
                &[],
                None,
            );

            assert!(
                text.starts_with(&format!("H-||||meta\n{below_header}")),
                "{text}"
            );
        }

        let packages = packages(&[("A-1", "done"), ("A-2", "working")]);

        assert_eq!(
            tree(
                false,
                None,
                &agents[..1],
                &[Session {
                    agents: agents[..2].to_vec(),
                    ..session("app", &packages)
                }],
                &[],
                None
            ),
            "H-||||meta\nAc|editor|job 1\nSc\nH-|running|||app\nP-|done|A-1|\nPl|working|A-2|\n\
             A-|editor|job 1\nA-|editor|job 2\n"
        );
    }

    #[test]
    fn the_meta_header_shows_a_name_with_the_id_on_its_own_line() {
        let scout = [agent("scout", "Locate strip code")];

        assert_eq!(
            tree(false, None, &scout, &[], &[], None),
            "H-||||meta\nA-|scout|Locate strip code\n"
        );
        assert_eq!(
            tree(
                true,
                Some(("alpha", "task-1211-1030")),
                &scout,
                &[],
                &[],
                None
            ),
            "Hv||||meta  alpha\nN-|task-1211-1030\nA-|scout|Locate strip code\n"
        );
    }

    #[test]
    fn a_long_tree_folds_done_packages_and_then_is_cut() {
        let app = packages(&[("A-1", "done"), ("A-2", "done"), ("A-3", "working")]);
        let lib = packages(&[("L-1", "done"), ("L-2", "waiting")]);
        let sessions = [session("app", &app), session("lib", &lib)];
        let full = "H-||||meta\nSc\nH-|running|||app\nP-|done|A-1|\nP-|done|A-2|\n\
                    Pl|working|A-3|\nS-\nH-|running|||lib\nP-|done|L-1|\nPl|waiting|L-2|\n";
        let folded = "H-||||meta\nSc\nH-|running|||app\nP-|done||done: A-1 A-2\n\
                      Pl|working|A-3|\nS-\nH-|running|||lib\nP-|done||done: L-1\n\
                      Pl|waiting|L-2|\n";

        for height in [None, Some(10), Some(50)] {
            assert_eq!(tree(false, None, &[], &sessions, &[], height), full);
        }
        assert_eq!(tree(false, None, &[], &sessions, &[], Some(9)), folded);
        assert_eq!(
            tree(false, None, &[], &sessions, &[], Some(5)),
            "H-||||meta\nSc\nH-|running|||app\nP-|done||done: A-1 A-2\nCl\n"
        );
        assert_eq!(tree(false, None, &[], &sessions, &[], Some(1)), "Cl\n");
    }

    #[test]
    fn text_keeps_printable_ascii_and_forty_bytes() {
        assert_eq!(
            text(b"  Gateway | wire #[fg=red] test \r"),
            "Gateway | wire #[fg=red] test"
        );
        assert_eq!(text(b"a\x1b[2J\x07\xff\xc3\xa4b"), "a?[2J????b");
        assert_eq!(text(&b"x".repeat(50)), "x".repeat(40));
    }

    #[test]
    fn titles_keep_whole_names_and_cut_only_the_title() {
        let session = format!("{}+{}", "a".repeat(64), "b".repeat(16));
        let package = "P".repeat(32);
        let path = std::env::temp_dir().join(format!("panel-titles-{}", std::process::id()));

        std::fs::write(
            &path,
            format!("{session} | {package} | {}\n", "t".repeat(50)),
        )
        .unwrap();

        let titles = titles(&path);

        std::fs::remove_file(&path).unwrap();
        assert_eq!(titles.len(), 1);
        assert_eq!(titles[0].session, session);
        assert_eq!(titles[0].package, package);
        assert_eq!(titles[0].title, "t".repeat(40));
    }
}
