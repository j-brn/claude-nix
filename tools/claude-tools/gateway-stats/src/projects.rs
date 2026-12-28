//! Which project a session belongs to, by the names of Claude's transcripts.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use usage_format::Project;

use crate::files::if_exists;

const MAX_SESSIONS: usize = 100_000;

/// The project of each session that has a transcript.
#[derive(Default)]
pub struct Sessions(HashMap<String, Project>);

impl Sessions {
    /// Lists the files `<project>/<uuid>.jsonl` in `projects` by name, without opening any. The
    /// project is only a hint, so a single one that cannot be listed is left out.
    ///
    /// # Errors
    ///
    /// When `projects` exists but cannot be listed.
    pub fn list(projects: &Path) -> io::Result<Self> {
        let mut sessions = Self::default();
        let entries = if_exists(fs::read_dir(projects))?;

        for project in entries.into_iter().flatten().flatten() {
            // The type of a symlink is that of the link, so none is followed.
            if !project.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }

            let name = Project::fit(&project.file_name().to_string_lossy());

            for transcript in fs::read_dir(project.path()).into_iter().flatten().flatten() {
                let transcript = transcript.file_name();
                let session = transcript.to_str().and_then(|n| n.strip_suffix(".jsonl"));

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

    /// The project of a record's session, whose id is `claude:<uuid>`, followed by `:` and more
    /// for a subagent.
    pub fn project(&self, id: &str) -> Project {
        let id = id.strip_prefix("claude:").unwrap_or(id);
        let session = id.split(':').next().unwrap_or_default();

        self.0
            .get(session)
            .cloned()
            .unwrap_or_else(Project::unknown)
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
        assert_eq!(sessions.project("claude:0"), project);
        assert_eq!(
            sessions.project(&format!("claude:{MAX_SESSIONS}")),
            Project::unknown()
        );
    }
}
