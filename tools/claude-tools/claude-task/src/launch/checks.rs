//! The checks a launch request passes before any prompt.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};
use std::{fs, io};

use host_service::{job, task};

use super::bind_entries::{Units, bind_entries, bind_source, binds, self_binds};
use crate::launcher::Launcher;
use crate::request::{Entry, GrantEntry, Reply, brief_name, is_name, with_line};
use crate::resolve::{Clash, Repo, candidate, check_repo};

/// A checked entry of a launch request.
pub(super) struct Launch<'a> {
    pub(super) repo: Repo,
    pub(super) line: Option<&'a str>,
    pub(super) preset: Option<&'a str>,
    pub(super) new: bool,
    pub(super) brief_name: &'a str,
    pub(super) brief_path: String,
    pub(super) running: Running,
}

/// What runs in the repository of a launch, as the prompt names it.
#[derive(Default)]
pub(super) struct Running {
    pub(super) jobs: Vec<Job>,
    /// The other tasks with a session in the repository.
    pub(super) tasks: BTreeSet<String>,
}

/// A running job.
#[derive(PartialEq, Eq)]
pub(super) struct Job {
    id: String,
    /// The name a session gave it, or its unit when it has no readable record.
    pub(super) name: String,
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

impl Known {
    fn remember(&mut self, repo: &Repo) {
        if !self.repos.iter().any(|other| other.path == repo.path) {
            self.repos.push(repo.clone());
        }
    }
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

                known.remember(&launch.repo);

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

        let mut launches: Vec<Launch> = checked.into_iter().flatten().collect();
        let running = self.check_jails(&launches)?;

        for (launch, running) in launches.iter_mut().zip(running) {
            launch.running = running;
        }

        Ok(launches)
    }

    /// Checks what `entries` name, and returns for each whether its repository is new to the task.
    pub(super) fn validate_grant(&self, entries: &[GrantEntry]) -> Result<Vec<bool>, Reply> {
        let members = self.members().clone();
        let mut known = Known {
            repos: members.clone(),
            members,
            used: Ok(String::new()),
        };
        let checked: Vec<Result<bool, &'static str>> = entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                check_names(entry.line.as_deref(), entry.preset.as_deref())?;

                if entries[..i].iter().any(|other| {
                    other.repo == entry.repo
                        && other.line == entry.line
                        && other.preset == entry.preset
                }) {
                    return Err("named twice");
                }

                let (repo, new) = self.entry_repo(&entry.repo, &known)?;

                check_repo(&self.projects, &repo)?;
                known.remember(&repo);

                Ok(new)
            })
            .collect();

        if !checked.iter().all(Result::is_ok) {
            let names: Vec<String> = entries.iter().map(GrantEntry::name).collect();

            return Err(Reply::refusing_each(names.iter().zip(&checked).map(
                |(name, checked)| (name.as_str(), checked.as_ref().err().copied()),
            )));
        }

        Ok(checked.into_iter().flatten().collect())
    }

    fn check_entry<'a>(
        &self,
        entry: &'a Entry,
        earlier: &[Entry],
        known: &Known,
    ) -> Result<Launch<'a>, &'static str> {
        check_names(entry.line.as_deref(), entry.preset.as_deref())?;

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
            running: Running::default(),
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

    /// Refuses `launches` when a jail other than a session of a task runs in one of their
    /// repositories, and returns what runs in each.
    pub(super) fn check_jails(&self, launches: &[Launch]) -> Result<Vec<Running>, Reply> {
        let names: Vec<String> = launches.iter().map(Launch::name).collect();
        let names = names.iter().map(String::as_str);
        let Some(units) = self.units() else {
            return Err(Reply::refusing(names, "systemctl failed"));
        };
        let reasons: Vec<Option<&'static str>> = launches
            .iter()
            .map(|launch| {
                let out = self.out_dir(&launch.session());

                if units.jails.iter().any(|unit| binds(unit, &out)) {
                    return Some("its session already runs");
                }

                // A jail bound above the repository or inside it can write the child's work
                // tree; only sessions of the repository, of this or another task, may run there.
                units
                    .jails
                    .iter()
                    .any(|unit| {
                        overlaps(unit, &launch.repo)
                            && self.session_tasks(unit, &launch.repo).is_empty()
                    })
                    .then_some("a jail runs in the repository")
            })
            .collect();

        if !reasons.iter().all(Option::is_none) {
            return Err(Reply::refusing_each(names.zip(reasons)));
        }

        launches
            .iter()
            .map(|launch| {
                Ok(Running {
                    jobs: self.running_jobs(&units, &launch.repo)?,
                    tasks: units
                        .jails
                        .iter()
                        .flat_map(|unit| self.session_tasks(unit, &launch.repo))
                        .filter(|task| *task != self.task)
                        .map(String::from)
                        .collect(),
                })
            })
            .collect::<io::Result<_>>()
            .map_err(|_| Reply::refusing(names, "systemctl failed"))
    }

    /// The tasks whose session in `repo` the jail `unit` is, none when it is no such session.
    fn session_tasks<'a>(&self, unit: &'a [String], repo: &Repo) -> Vec<&'a str> {
        let dirs = self_binds(unit);

        // The slug is only the last name of the path, so another repository can have it too.
        if !dirs.contains(&repo.path.as_str()) {
            return Vec::new();
        }

        dirs.into_iter()
            .filter_map(|dir| self.session_task(dir, &repo.slug))
            .collect()
    }

    /// The jobs in `repo` whose command has not ended.
    fn running_jobs(&self, units: &Units, repo: &Repo) -> io::Result<Vec<Job>> {
        let ids: Vec<&str> = units
            .jobs
            .iter()
            .filter(|(_, binds)| overlaps(binds, repo))
            .map(|(id, _)| id.as_str())
            .collect();
        let states = job::states(Command::new(&self.systemctl), &ids, job::STATES_TIMEOUT)?;

        Ok(ids
            .into_iter()
            .zip(states)
            .filter(|(_, status)| status.state.runs())
            .map(|(id, _)| Job {
                name: job::Record::read(&job::dir(&self.home, id))
                    .map_or_else(|_| job::unit(id), |record| record.name),
                id: id.into(),
            })
            .collect())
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

    pub(super) fn units(&self) -> Option<Units> {
        let output = Command::new(&self.systemctl)
            .args([
                "--user",
                "show",
                "claude-jail-*.service",
                "claude-job-*.service",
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

        bind_entries(&String::from_utf8_lossy(&output.stdout))
    }
}

fn check_names(line: Option<&str>, preset: Option<&str>) -> Result<(), &'static str> {
    if line.is_some_and(|line| !task::is_line(line.as_bytes())) {
        return Err("invalid line");
    }

    if preset.is_some_and(|preset| !is_name(preset.as_bytes(), b"._-")) {
        return Err("invalid preset");
    }

    Ok(())
}

/// Whether a unit binds `repo`, a directory above it or one inside it.
fn overlaps(unit: &[String], repo: &Repo) -> bool {
    let repo = Path::new(&repo.path);

    unit.iter()
        .map(|entry| bind_source(entry))
        .filter(|source| !source.is_empty())
        .any(|source| repo.starts_with(source) || Path::new(source).starts_with(repo))
}
