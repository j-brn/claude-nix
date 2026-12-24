//! The checks a launch request passes before any prompt.

use std::path::Path;
use std::process::{Command, Stdio};
use std::{fs, io};

use host_service::task;

use super::bind_entries::{bind_entries, bind_source, binds, binds_a_session};
use crate::launcher::Launcher;
use crate::request::{Entry, Reply, brief_name, is_name, with_line};
use crate::resolve::{Clash, Repo, candidate, check_repo};

/// A checked entry of a launch request.
pub(super) struct Launch<'a> {
    pub(super) repo: Repo,
    pub(super) line: Option<&'a str>,
    pub(super) preset: Option<&'a str>,
    pub(super) new: bool,
    pub(super) brief_name: &'a str,
    pub(super) brief_path: String,
}

impl Launch<'_> {
    pub(super) fn session(&self) -> String {
        with_line(&self.repo.slug, self.line)
    }

    pub(super) fn name(&self) -> String {
        with_line(&self.repo.path, self.line)
    }
}

/// What the entries of one request are checked against.
struct Known {
    members: Vec<Repo>,
    /// The members and the new repositories of the entries that passed so far.
    repos: Vec<Repo>,
    /// The spent briefs, one `<session>/<brief>` per line.
    used: io::Result<String>,
}

impl Launcher {
    pub(super) fn validate<'a>(&self, entries: &'a [Entry]) -> Result<Vec<Launch<'a>>, Reply> {
        let used = match fs::read_to_string(self.task_path(".state/used")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            used => used,
        };
        let members = self.members().clone();
        let mut known = Known {
            repos: members.clone(),
            members,
            used,
        };
        let checked: Vec<Result<Launch, &'static str>> = entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let launch = self.check_entry(entry, &entries[..i], &known)?;

                if launch.new && !known.repos.iter().any(|repo| repo.path == launch.repo.path) {
                    known.repos.push(launch.repo.clone());
                }

                Ok(launch)
            })
            .collect();

        let names: Vec<String> = entries.iter().map(Entry::name).collect();

        if !checked.iter().all(Result::is_ok) {
            return Err(Reply::refusing_each(names.iter().zip(&checked).map(
                |(name, checked)| (name.as_str(), checked.as_ref().err().copied()),
            )));
        }

        // Every repository of the task is bound into each child, and the jail
        // refuses to start when one of them fails its check.
        if known
            .members
            .iter()
            .any(|repo| check_repo(&self.projects, repo).is_err())
        {
            return Err(Reply::refusing(
                names.iter().map(String::as_str),
                "a task repository is unusable",
            ));
        }

        let launches: Vec<Launch> = checked.into_iter().flatten().collect();

        self.check_jails(&launches)?;

        Ok(launches)
    }

    fn check_entry<'a>(
        &self,
        entry: &'a Entry,
        earlier: &[Entry],
        known: &Known,
    ) -> Result<Launch<'a>, &'static str> {
        if entry
            .line
            .as_ref()
            .is_some_and(|line| !task::is_line(line.as_bytes()))
        {
            return Err("invalid line");
        }

        if entry
            .preset
            .as_ref()
            .is_some_and(|preset| !is_name(preset.as_bytes(), b"._-"))
        {
            return Err("invalid preset");
        }

        if earlier
            .iter()
            .any(|other| other.repo == entry.repo && other.line == entry.line)
        {
            return Err("named twice");
        }

        let (repo, new) = self.entry_repo(&entry.repo, known)?;
        let launch = Launch {
            repo,
            line: entry.line.as_deref(),
            preset: entry.preset.as_deref(),
            new,
            brief_name: &entry.brief,
            brief_path: String::new(),
        };
        let session = launch.session();

        check_repo(&self.projects, &launch.repo)?;
        let brief = self.check_brief(&session, &entry.brief)?;
        let spent = format!("{session}/{}", entry.brief);

        if known
            .used
            .as_ref()
            .map_err(|_| "used briefs unreadable")?
            .lines()
            .any(|line| line == spent)
        {
            return Err("brief already used");
        }

        Ok(Launch {
            brief_path: brief,
            ..launch
        })
    }

    /// The repository at `path` and whether it is new to the task.
    fn entry_repo(&self, path: &str, known: &Known) -> Result<(Repo, bool), &'static str> {
        match known.members.iter().find(|repo| repo.path == path) {
            Some(repo) => Ok((repo.clone(), false)),
            None if !self.discovery => Err("not in the task"),
            // A main and a line entry for one new repository are the same candidate.
            None => match known.repos.iter().find(|repo| repo.path == path) {
                Some(repo) => Ok((repo.clone(), true)),
                None => {
                    let repo = candidate(&known.repos, path).map_err(|clash| match clash {
                        Clash::Invalid => "invalid repository path",
                        Clash::Slug(_) => "slug already used in the task",
                        Clash::Nested(_) => "nested with a task repository",
                    })?;

                    Ok((repo, true))
                }
            },
        }
    }

    pub(super) fn check_jails(&self, launches: &[Launch]) -> Result<(), Reply> {
        let names: Vec<String> = launches.iter().map(Launch::name).collect();
        let names = names.iter().map(String::as_str);
        let Some(units) = self.jail_binds() else {
            return Err(Reply::refusing(names, "systemctl failed"));
        };
        let reasons: Vec<Option<&'static str>> = launches
            .iter()
            .map(|launch| {
                let out = self.out_dir(&launch.session());
                let repo = Path::new(&launch.repo.path);

                if units.iter().any(|unit| binds(unit, &out)) {
                    return Some("its session already runs");
                }

                // A jail bound above the repository or inside it can write the child's work
                // tree; only another session of the repository in this task may run there.
                units
                    .iter()
                    .filter(|unit| {
                        !binds_a_session(unit, |dir| self.session_out(dir, &launch.repo.slug))
                    })
                    .flatten()
                    .map(|entry| bind_source(entry))
                    .filter(|source| !source.is_empty())
                    .any(|source| repo.starts_with(source) || Path::new(source).starts_with(repo))
                    .then_some("a jail runs in the repository")
            })
            .collect();

        if reasons.iter().all(Option::is_none) {
            return Ok(());
        }

        Err(Reply::refusing_each(names.zip(reasons)))
    }

    fn check_brief(&self, session: &str, name: &str) -> Result<String, &'static str> {
        if !brief_name(name) {
            return Err("invalid brief name");
        }

        let brief = self.task_path(&format!("/repos/{session}/{name}"));
        // The meta orchestrator's jail can write this tree, so the real path is
        // read from the opened file rather than trusted from the name.
        let (file, real) =
            host_service::open_held(Path::new(&brief)).map_err(|_| "brief not found")?;

        // One reason for every failure, so a swapped symlink cannot probe host paths.
        if real != Path::new(&brief) || !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err("brief not found");
        }

        Ok(brief)
    }

    pub(super) fn jail_binds(&self) -> Option<Vec<Vec<String>>> {
        let output = Command::new(&self.systemctl)
            .args([
                "--user",
                "show",
                "claude-jail-*.service",
                "-p",
                "Id",
                "-p",
                "BindPaths",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .ok()
            .filter(|output| output.status.success())?;

        bind_entries(&String::from_utf8_lossy(&output.stdout)).map(|units| {
            units
                .into_iter()
                .map(|unit| unit.into_iter().map(String::from).collect())
                .collect()
        })
    }
}
