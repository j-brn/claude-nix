//! The task directory layout and checks that claude-task and claude-jail share.

use std::path::Path;
use std::{fs, io};

/// The task root, relative to HOME.
pub const ROOT: &str = ".local/state/claude-task";

/// Whether a session is the meta orchestrator (`meta`) or a child session (`child`).
pub const ENV_ROLE: &str = "CLAUDE_TASK_ROLE";

/// The task directory.
pub const ENV_DIR: &str = "CLAUDE_TASK_DIR";

/// The out directory of a child session.
pub const ENV_OUT: &str = "CLAUDE_TASK_OUT";

/// The launcher's socket, for the meta orchestrator.
pub const ENV_SOCK: &str = "CLAUDE_TASK_SOCK";

/// The directories a session opens beside its own, joined by colons.
pub const ENV_ADD_DIRS: &str = "CLAUDE_TASK_ADD_DIRS";

/// The projects directory, which the meta orchestrator of a discovery task may read.
pub const ENV_PROJECTS: &str = "CLAUDE_TASK_PROJECTS";

/// The directory a session writes its handoffs to.
pub const ENV_HANDOFF_DIR: &str = "CLAUDE_HANDOFF_DIR";

/// The handoff or brief a session starts from.
pub const ENV_HANDOFF_FILE: &str = "CLAUDE_HANDOFF_FILE";

/// The paths the jail binds read-only for a task, joined by colons.
pub const ENV_BIND_RO: &str = "CLAUDE_BIND_RO";

/// The paths the jail binds writable for a task, joined by colons.
pub const ENV_BIND_RW: &str = "CLAUDE_BIND_RW";

/// The task variables the jail passes on to a meta orchestrator or child session.
pub const ENV: [&str; 8] = [
    ENV_ROLE,
    ENV_DIR,
    ENV_OUT,
    ENV_SOCK,
    ENV_ADD_DIRS,
    ENV_PROJECTS,
    ENV_HANDOFF_DIR,
    ENV_HANDOFF_FILE,
];

/// Whether and how a session may use the SSH agent: `confirm`, `auto` or `off`.
pub const ENV_SSH_AGENT: &str = "CLAUDE_SSH_AGENT";

/// How a session fetches over SSH: `prompt` or `relay`.
pub const ENV_SSH_FETCH: &str = "CLAUDE_SSH_FETCH";

/// Whether the review pages of a session stay on this machine: `local` or unset.
pub const ENV_REVIEW: &str = "CLAUDE_REVIEW";

/// Whether a session gets the host command broker: `on` or `off`.
pub const ENV_HOST_EXEC: &str = "CLAUDE_HOST_EXEC";

/// Whether a session gets the GPU: `1` or `0`.
pub const ENV_GPU: &str = "CLAUDE_GPU";

/// Whether a session routes through the gateway: `1` or `0`.
pub const ENV_GATEWAY: &str = "CLAUDE_GATEWAY";

/// The provider preset of a session.
pub const ENV_PRESET: &str = "CLAUDE_PRESET";

/// The preset a session gets when [`ENV_PRESET`] is unset or empty.
pub const DEFAULT_PRESET: &str = "anthropic";

/// The name prefixes of the task variables, which a session started outside the task must not inherit.
pub const PREFIXES: [&str; 3] = ["CLAUDE_TASK_", "CLAUDE_BIND_", "CLAUDE_HANDOFF_"];

/// Whether `name` is a task name: `[a-z0-9][a-z0-9-]{0,31}`.
pub fn is_name(name: &[u8]) -> bool {
    let lower_or_digit = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();

    match name {
        [head, tail @ ..] => {
            name.len() <= 32
                && lower_or_digit(head)
                && tail.iter().all(|b| lower_or_digit(b) || *b == b'-')
        }
        [] => false,
    }
}

/// Whether `id` is a generated task id: `task-MMDD-HHMM`, with `-2` to `-9` appended on a clash.
pub fn is_generated(id: &[u8]) -> bool {
    let four_digits = |part: &[u8]| part.len() == 4 && part.iter().all(u8::is_ascii_digit);
    let parts: Vec<&[u8]> = id.split(|&b| b == b'-').collect();

    match parts[..] {
        [b"task", date, time, ref clash @ ..] => {
            four_digits(date) && four_digits(time) && matches!(clash, [] | [[b'2'..=b'9']])
        }
        _ => false,
    }
}

/// Whether `name` can name a task with a generated id: a task name that does not start with `task-`.
pub fn is_given_name(name: &[u8]) -> bool {
    is_name(name) && !name.starts_with(b"task-")
}

/// The task id that `task` stands for in the task root `root`: the target of the symlink
/// `<root>/<task>`, or `task` itself when that is no symlink.
///
/// # Errors
///
/// Fails when `task` or the target is not a task name, the target has no directory in `root`, or
/// the link cannot be read.
pub fn resolve(root: &Path, task: &str) -> io::Result<String> {
    if !is_name(task.as_bytes()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a task name",
        ));
    }

    let path = root.join(task);

    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_symlink() => {}
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => return Ok(task.into()),
    }

    let target = fs::read_link(&path)?;
    let id = target
        .to_str()
        .filter(|id| is_name(id.as_bytes()))
        .ok_or_else(|| io::Error::other("the link target is not a task name"))?;

    if !fs::symlink_metadata(root.join(id)).is_ok_and(|meta| meta.is_dir()) {
        return Err(io::Error::other("the link target is not a task directory"));
    }

    Ok(id.into())
}

/// The name of the task id `id`: an entry of the task root `root` that is a symlink whose
/// target is exactly `id`, the first in byte order when there are several.
///
/// # Errors
///
/// Fails when `root` cannot be read.
pub fn name_of(root: &Path, id: &str) -> io::Result<Option<String>> {
    let mut found: Option<String> = None;

    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };

        if is_given_name(name.as_bytes())
            && entry.file_type().is_ok_and(|kind| kind.is_symlink())
            && fs::read_link(entry.path()).is_ok_and(|target| target.as_os_str() == id)
            && found.as_ref().is_none_or(|first| name < *first)
        {
            found = Some(name);
        }
    }

    Ok(found)
}

/// Whether `slug` is a child session's slug: `[A-Za-z0-9_][A-Za-z0-9_-]{0,63}`.
pub fn is_slug(slug: &[u8]) -> bool {
    let word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';

    match slug {
        [head, tail @ ..] => {
            slug.len() <= 64 && word(head) && tail.iter().all(|b| word(b) || *b == b'-')
        }
        [] => false,
    }
}

/// Whether `line` names a line of work in a repository: `[a-z0-9][a-z0-9-]{0,15}`.
pub fn is_line(line: &[u8]) -> bool {
    match line {
        [head, tail @ ..] => {
            line.len() <= 16
                && (head.is_ascii_lowercase() || head.is_ascii_digit())
                && tail
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        }
        [] => false,
    }
}

/// Whether `session` is a session slug: a slug for a repository's main session, or
/// `<slug>+<line>` for a line session.
pub fn is_session(session: &[u8]) -> bool {
    match session.iter().position(|&b| b == b'+') {
        Some(plus) => is_slug(&session[..plus]) && is_line(&session[plus + 1..]),
        None => is_slug(session),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn task_names_follow_their_pattern() {
        assert!(is_name(b"a") && is_name(b"0-x") && is_name(&[b'a'; 32]));
        assert!(!is_name(b"") && !is_name(b"-a") && !is_name(b"A") && !is_name(&[b'a'; 33]));
        assert!(!is_name(b"a.b") && !is_name(b"a/b"));
    }

    #[test]
    fn generated_ids_and_given_names_follow_their_patterns() {
        for id in ["task-1211-1030", "task-0101-0000-2", "task-9999-9999-9"] {
            assert!(is_generated(id.as_bytes()), "{id}");
        }
        for id in [
            "task-1211-103",
            "task-1211-10300",
            "task-1211-1030-1",
            "task-1211-1030-10",
            "task-1211-1030-",
            "task-12a1-1030",
            "task--1211-1030",
            "Task-1211-1030",
            "x-1211-1030",
            "demo",
            "",
        ] {
            assert!(!is_generated(id.as_bytes()), "{id}");
        }
        assert!(is_given_name(b"alpha") && is_given_name(b"task") && is_given_name(b"tasks-a"));
        assert!(!is_given_name(b"task-") && !is_given_name(b"task-a") && !is_given_name(b"A"));
    }

    fn root(name: &str) -> PathBuf {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("host-service-{name}-{}", std::process::id()));

        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn resolve_follows_one_checked_link_in_the_root() {
        let root = root("resolve");

        fs::create_dir(root.join("task-1211-1030")).unwrap();
        fs::create_dir(root.join("demo")).unwrap();
        fs::write(root.join("file"), "").unwrap();
        for (name, target) in [
            ("alpha", "task-1211-1030"),
            ("dangling", "task-1211-1031"),
            ("chain", "alpha"),
            ("upward", "../task-1211-1030"),
            ("absolute", &*root.join("demo").display().to_string()),
            ("upper", "Demo"),
            ("onfile", "file"),
        ] {
            symlink(target, root.join(name)).unwrap();
        }

        let resolved: Vec<_> = [
            "alpha", "demo", "new", "dangling", "chain", "upward", "absolute", "upper", "onfile",
            "a/b",
        ]
        .map(|task| resolve(&root, task).map_err(|e| e.to_string()))
        .into();

        fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            resolved,
            [
                Ok("task-1211-1030".into()),
                Ok("demo".into()),
                Ok("new".into()),
                Err("the link target is not a task directory".into()),
                Err("the link target is not a task directory".into()),
                Err("the link target is not a task name".into()),
                Err("the link target is not a task name".into()),
                Err("the link target is not a task name".into()),
                Err("the link target is not a task directory".into()),
                Err("not a task name".into()),
            ]
        );
    }

    #[test]
    fn name_of_finds_only_a_given_name_linked_to_exactly_the_id() {
        let root = root("name-of");
        let id = "task-1211-1030";

        fs::create_dir(root.join(id)).unwrap();
        fs::create_dir(root.join("plain")).unwrap();
        for (name, target) in [
            ("task-1211-1031", id),
            ("Upper", id),
            ("dotted", "./task-1211-1030"),
            ("other", "task-1211-1031"),
        ] {
            symlink(target, root.join(name)).unwrap();
        }

        let before = name_of(&root, id).unwrap();

        symlink(id, root.join("zeta")).unwrap();
        symlink(id, root.join("beta")).unwrap();

        let after = name_of(&root, id).unwrap();

        fs::remove_dir_all(&root).unwrap();
        assert_eq!((before, after), (None, Some("beta".into())));
    }

    #[test]
    fn slugs_follow_their_pattern() {
        assert!(is_slug(b"lib_rs") && is_slug(b"_a-B") && is_slug(&[b'a'; 64]));
        assert!(!is_slug(b"") && !is_slug(b"-a") && !is_slug(b"=a") && !is_slug(&[b'a'; 65]));
        assert!(!is_slug(b"a.b") && !is_slug(b"a#{b}") && !is_slug(b"a b"));
    }

    #[test]
    fn lines_follow_their_pattern() {
        assert!(is_line(b"api") && is_line(b"0") && is_line(b"a-") && is_line(&[b'a'; 16]));
        assert!(!is_line(b"") && !is_line(&[b'a'; 17]) && !is_line(b"Api") && !is_line(b"-a"));
        assert!(!is_line(b"a+b") && !is_line(b"a_b") && !is_line("\u{e9}".as_bytes()));
    }

    #[test]
    fn sessions_are_a_slug_with_an_optional_line() {
        let long = [&[b'a'; 64][..], b"+api"].concat();

        assert!(is_session(b"app") && is_session(b"app+api") && is_session(&long));
        assert!(is_session(b"lib_rs+0") && !is_session(b""));
        for session in ["app+", "+api", "app+API", "app+a+b", "-app+api", "app+-api"] {
            assert!(!is_session(session.as_bytes()), "{session}");
        }
        assert!(!is_session(&[&[b'a'; 65][..], b"+api"].concat()));
    }
}
