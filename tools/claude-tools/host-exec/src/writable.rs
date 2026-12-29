//! Which environment values and paths the jail can write to.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::{env, fs};

use host_service::{TMUX_ENV, json_string, printable, task, wrap_words};

use crate::request::{WRAP, wrap};
use crate::unlock::PIPE_ENV;

/// The directories the jail can write to, each as written and with its symlinks resolved.
pub(crate) struct Writable {
    roots: Vec<PathBuf>,
}

impl Writable {
    pub(crate) fn new(roots: &[PathBuf]) -> Self {
        Self {
            roots: roots
                .iter()
                .map(|p| lexical(p))
                .chain(roots.iter().map(|p| realpath(p)))
                .collect(),
        }
    }

    /// `sentence` for a prompt with the directories after it.
    pub(crate) fn list_after(&self, sentence: &str) -> String {
        let roots = self.describe();
        let list = roots.join(", ");

        // The jail can create a root whose name would begin a row anywhere in it.
        if roots
            .iter()
            .any(|root| root.contains(' ') || root.len() > WRAP)
        {
            format!("{}\n{}", wrap_words(sentence, WRAP), wrap(&list))
        } else {
            wrap_words(&format!("{sentence} {list}."), WRAP)
        }
    }

    /// The directories in printable ASCII, each once and with the home directory as `~`.
    fn describe(&self) -> Vec<String> {
        let home = env::var_os("HOME").map(PathBuf::from);
        let mut roots: Vec<String> = Vec::new();

        for root in &self.roots {
            let shown = match home.as_deref().map(|h| root.strip_prefix(h)) {
                Some(Ok(rest)) if rest.as_os_str().is_empty() => "~".to_owned(),
                Some(Ok(rest)) => format!("~/{}", rest.display()),
                _ => root.display().to_string(),
            };
            // A jail can create a root (a git worktree), so its name must not add prompt lines
            // or fake list entries.
            let shown = if printable(shown.as_bytes()) && !shown.contains(',') {
                shown
            } else {
                json_string(&shown)
            };

            if !roots.contains(&shown) {
                roots.push(shown);
            }
        }

        roots
    }

    pub(crate) fn safe_env(&self) -> Vec<(OsString, OsString)> {
        // BASH_ENV, PYTHONPATH, LD_PRELOAD and the like would load jail-written
        // files into an approved command.
        env::vars_os()
            .filter_map(|(name, value)| {
                if belongs_to_session(&name) {
                    None
                } else if name == "PATH" {
                    Some((name, self.safe_path(value.as_bytes())))
                } else if self.jail_reachable(value.as_bytes()) {
                    None
                } else {
                    Some((name, value))
                }
            })
            .collect()
    }

    fn jail_reachable(&self, value: &[u8]) -> bool {
        // An empty list element means the cwd, which is in the repo.
        if value.contains(&b':') && value.split(|&b| b == b':').any(<[u8]>::is_empty) {
            return true;
        }

        value
            .split(|&b| matches!(b, b':' | b'=' | b';' | b',') || b.is_ascii_whitespace())
            .filter(|t| !t.is_empty())
            .any(|t| {
                if t.starts_with(b"/") {
                    self.jail_writable(t)
                } else {
                    t.starts_with(b".") || t.contains(&b'/')
                }
            })
    }

    fn safe_path(&self, value: &[u8]) -> OsString {
        // An empty or relative entry means the cwd, and the jail can plant
        // binaries in the paths it can write; an approved sudo would run them.
        let kept: Vec<&[u8]> = value
            .split(|&b| b == b':')
            .filter(|e| e.starts_with(b"/") && !self.jail_writable(e))
            .collect();

        OsString::from_vec(kept.join(&b':'))
    }

    fn jail_writable(&self, entry: &[u8]) -> bool {
        let entry = Path::new(OsStr::from_bytes(entry));
        let (lexical, real) = (lexical(entry), realpath(entry));

        self.roots
            .iter()
            .any(|root| lexical.starts_with(root) || real.starts_with(root))
    }
}

/// Whether the variable `name` ties a program to the session: to the launcher's private tmux server,
/// to the FIFO of a command that waits for the vault, or to the jail's task role, which a claude it
/// starts would take on. Nothing the broker starts inherits such a variable. `claude-unlock-wait`
/// still reaches the private servers, by their socket paths, to show its notice.
pub(crate) fn belongs_to_session(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name == PIPE_ENV || TMUX_ENV.contains(&name))
        || task::PREFIXES
            .iter()
            .any(|prefix| name.as_bytes().starts_with(prefix.as_bytes()))
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");

    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }

    out
}

// A missing tail is kept as written, so an entry the jail could still create
// under a symlink into a writable root resolves into that root.
pub(crate) fn realpath(path: &Path) -> PathBuf {
    fn names(path: &Path) -> impl Iterator<Item = OsString> {
        path.components().rev().filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some("..".into()),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
        })
    }

    let mut resolved = PathBuf::from("/");
    let mut todo: Vec<OsString> = names(path).collect();
    let mut links = 0;

    while let Some(name) = todo.pop() {
        if name == ".." {
            resolved.pop();
            continue;
        }

        let next = resolved.join(&name);

        match fs::read_link(&next) {
            Ok(target) if links < 40 => {
                links += 1;

                if target.is_absolute() {
                    resolved = PathBuf::from("/");
                }

                todo.extend(names(&target));
            }
            _ => resolved = next,
        }
    }

    resolved
}
