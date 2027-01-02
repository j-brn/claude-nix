//! Which project or task a session belongs to, by the names of files.

use std::collections::HashMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use usage_format::{Project, TaskName};

use crate::files::if_exists;

const MAX_SESSIONS: usize = 100_000;

/// The project or task of each session that has a file.
#[derive(Default)]
pub struct Sessions(HashMap<String, Project>);

impl Sessions {
    /// The projects, by Claude's transcripts `<project>/<uuid>.jsonl` in `projects`.
    ///
    /// # Errors
    ///
    /// When `projects` exists but cannot be listed.
    pub fn of_projects(projects: &Path) -> io::Result<Self> {
        Self::list(projects, ".jsonl", |name| Some(Project::fit(name)))
    }

    /// The tasks, by the files `<task id>/<uuid>` in `task_sessions`.
    ///
    /// # Errors
    ///
    /// When `task_sessions` cannot be listed, unless it is no directory or may not be read.
    pub fn of_tasks(task_sessions: &Path) -> io::Result<Self> {
        let listed = Self::list(task_sessions, "", |name| {
            TaskName::new(name).ok().map(|id| Project::fit(id.as_str()))
        });

        match listed {
            // A session can put a file there or take the permissions away, which must not keep every
            // day from being done.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::NotADirectory | ErrorKind::PermissionDenied
                ) =>
            {
                Ok(Self::default())
            }
            listed => listed,
        }
    }

    /// Lists the files `<directory>/<uuid><suffix>` in `dir` by name, without opening any. Their
    /// directory is only a hint, so a single one that cannot be listed is left out, like one
    /// without a name.
    fn list(dir: &Path, suffix: &str, name: fn(&str) -> Option<Project>) -> io::Result<Self> {
        let mut sessions = Self::default();
        let entries = if_exists(fs::read_dir(dir))?;

        for directory in entries.into_iter().flatten().flatten() {
            // The type of a symlink is that of the link, so none is followed.
            if !directory.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }

            let Some(name) = name(&directory.file_name().to_string_lossy()) else {
                continue;
            };

            for file in fs::read_dir(directory.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                let file = file.file_name();
                let session = file.to_str().and_then(|n| n.strip_suffix(suffix));

                if let Some(session) = session.filter(|session| is_uuid(session)) {
                    sessions.add(session, &name);
                }
            }
        }

        Ok(sessions)
    }

    fn add(&mut self, session: &str, project: &Project) {
        if let Some(known) = self.0.get_mut(session) {
            *known = Project::ambiguous();
        } else if self.0.len() < MAX_SESSIONS {
            self.0.insert(session.to_owned(), project.clone());
        }
    }

    /// The project or task of a record's session, `None` without a file. The session's id is
    /// `claude:<uuid>`, followed by `:` and more for a subagent.
    pub fn of_session(&self, id: &str) -> Option<&Project> {
        let id = id.strip_prefix("claude:").unwrap_or(id);
        let session = id.split(':').next().unwrap_or_default();

        self.0.get(session)
    }
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_beyond_the_most_are_unknown() {
        let mut sessions = Sessions::default();
        let project = Project::fit("demo");

        for i in 0..=MAX_SESSIONS {
            sessions.add(&i.to_string(), &project);
        }

        assert_eq!(sessions.0.len(), MAX_SESSIONS);
        assert_eq!(sessions.of_session("claude:0"), Some(&project));
        assert_eq!(sessions.of_session(&format!("claude:{MAX_SESSIONS}")), None);
    }
}
