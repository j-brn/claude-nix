//! Commands and jobs that the user approves ahead.

use std::fs::File;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant, UNIX_EPOCH};

use host_service::{boottime, gone, json_string, task, wrap_words};

use crate::broker::{Broker, Client};
use crate::cwd::{open_dir, opened_path};
use crate::request::{
    GrantCommand, GrantJob, GrantRequest, GrantTerms, HostCommand, JobRequest, Mode, Refusal,
    Request, WRAP, valid_reason, validate, wrap,
};

/// The grant of a session, if it has one.
#[derive(Default)]
pub(crate) struct Grants {
    // From the user's yes until the revoke, also past its deadline.
    current: Option<Grant>,
    // Counts grants and revokes, so that a request notices one that came before its answer.
    changes: u64,
}

impl Grants {
    /// Whether the user is away, also when the deadline has passed.
    fn is_away(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|grant| grant.terms.mode == Mode::Away)
    }

    /// The entry that allows `command` now.
    fn find(&mut self, command: &HostCommand) -> Option<&mut GrantCommand> {
        self.current.as_mut()?.find(command, boottime())
    }
}

/// What runs without a prompt until a deadline.
struct Grant {
    // As `boottime` counts.
    until: Duration,
    // Whether the prompt showed the jobs of a repository with a .git.
    git: bool,
    terms: GrantTerms,
}

impl Grant {
    /// The entry that allows `command` at the time `now`.
    fn find(&mut self, command: &HostCommand, now: Duration) -> Option<&mut GrantCommand> {
        self.terms.commands.iter_mut().find(|granted| {
            now < self.until
                && granted.runs > 0
                && granted.cmd == command.cmd
                && granted.cwd == command.cwd
        })
    }

    /// The entry that allows the job `name` at the time `now`.
    fn find_job(
        &mut self,
        name: &str,
        command: &HostCommand,
        now: Duration,
    ) -> Option<&mut GrantJob> {
        self.terms.jobs.iter_mut().find(|granted| {
            now < self.until
                && granted.runs > 0
                && granted.name == name
                && granted.cmd == command.cmd
                && granted.cwd == command.cwd
        })
    }
}

impl Broker {
    fn lock_grants(&self) -> MutexGuard<'_, Grants> {
        self.grants
            .lock()
            .expect("nothing panics holding the grants")
    }

    /// Runs or refuses what `request` starts, as the grant says. Returns false when the request is
    /// to be answered as without a grant.
    pub(crate) fn answer_ahead(
        &'static self,
        conn: &Arc<UnixStream>,
        client: Client,
        request: &Request,
    ) -> bool {
        match request {
            Request::Command(command) => self.start_granted(conn, client, command),
            Request::Job(JobRequest::Start {
                name,
                cmd,
                cwd,
                reason,
            }) => {
                let command = HostCommand {
                    cmd: cmd.clone(),
                    cwd: cwd.clone(),
                    reason: reason.clone(),
                };

                self.start_granted_job(client, name, command)
            }
            Request::Job(
                JobRequest::List {} | JobRequest::Logs { .. } | JobRequest::Stop { .. },
            )
            | Request::Grant(_) => false,
        }
    }

    /// Refuses `cmd` in `cwd`, which `grants` do not allow, when the user is away, and returns
    /// whether it did.
    fn refuse_if_away(
        &self,
        client: Client,
        grants: MutexGuard<Grants>,
        cmd: &str,
        cwd: &str,
    ) -> bool {
        let is_away = grants.is_away();

        drop(grants);

        if is_away {
            self.note(
                "refused",
                &format!(
                    "reason=not-granted cwd={} cmd={}",
                    json_string(cwd),
                    json_string(cmd)
                ),
            );
            self.refuse(client, Refusal::NotGranted);
        }

        is_away
    }

    /// Runs `command` when the grant has a run of it left. Its directory has to be named by the real
    /// path. Without such a run nothing looks at the filesystem, and every refusal of a valid command
    /// reads the same, so that the jail cannot probe host paths unseen.
    fn start_granted(
        &'static self,
        conn: &Arc<UnixStream>,
        client: Client,
        command: &HostCommand,
    ) -> bool {
        let HostCommand { cmd, cwd, reason } = command;
        // Held until the command has started, so that none starts after a revoke was confirmed.
        let mut grants = self.lock_grants();
        let is_decided = grants.is_away() || grants.find(command).is_some();

        if is_decided && let Err(refusal) = validate(cmd, cwd, reason) {
            drop(grants);
            self.invalid(client, refusal, cmd);
            return true;
        }

        let found = grants
            .find(command)
            .and_then(|granted| Some((granted, open_granted(cwd)?)));
        let Some((granted, dir)) = found else {
            return self.refuse_if_away(client, grants, cmd, cwd);
        };

        granted.runs -= 1;
        self.note(
            "granted",
            &format!(
                "{}left={} cwd={} cmd={} reason={}",
                self.meta_subject(),
                granted.runs,
                json_string(cwd),
                json_string(cmd),
                json_string(reason)
            ),
        );

        // Nobody may be there to unlock the vault, so a command that finds it locked must not wait.
        let unlock_until = UNIX_EPOCH.elapsed().unwrap_or_default();
        let child = self.run_bash(client, cmd, &dir, unlock_until, None);

        drop(grants);

        if let Some(child) = child {
            self.stream(Arc::clone(conn), child, cmd.clone(), None);
        }

        true
    }

    /// Starts the job `name` when the grant has a start of it left and its directory and the
    /// repository's `.git` are as the prompt showed them. A job that is not listed makes nothing look
    /// at the filesystem, and every change reads the same, as in [`Self::start_granted`].
    fn start_granted_job(&self, client: Client, name: &str, command: HostCommand) -> bool {
        let HostCommand { cmd, cwd, reason } = &command;
        let mut grants = self.lock_grants();
        let listed = grants.current.as_mut().and_then(|grant| {
            grant
                .find_job(name, &command, boottime())
                .is_some()
                .then_some(grant.git)
        });
        let Some(git) = listed else {
            return self.refuse_if_away(client, grants, cmd, cwd);
        };

        drop(grants);

        if let Err(refusal) = validate(cmd, cwd, reason) {
            self.invalid(client, refusal, cmd);
            return true;
        }

        if open_granted(cwd).is_none() || self.jobs.has_git() != git {
            return self.refuse_if_away(client, self.lock_grants(), cmd, cwd);
        }

        if let Err(message) = self.jobs.check_free(name) {
            self.fail_job(client, name, &message);
            return true;
        }

        // Matched again, since the grant may have been used, revoked or replaced meanwhile. Not held
        // during the start, which can take minutes.
        let mut grants = self.lock_grants();
        let granted = grants
            .current
            .as_mut()
            .filter(|grant| grant.git == git)
            .and_then(|grant| grant.find_job(name, &command, boottime()));
        let Some(granted) = granted else {
            return self.refuse_if_away(client, grants, cmd, cwd);
        };

        granted.runs -= 1;
        self.note(
            "granted",
            &format!(
                "job={name} left={} cwd={} cmd={} reason={}",
                granted.runs,
                json_string(cwd),
                json_string(cmd),
                json_string(reason)
            ),
        );
        drop(grants);

        self.launch_job(client, name, cwd.clone(), git, command);

        true
    }

    /// Answers `request`; the caller has refused all but a revoke while a prompt is open.
    pub(crate) fn answer_grant(&self, client: Client, request: GrantRequest) {
        match request {
            GrantRequest::Request(terms) => self.request_grant(client, terms),
            GrantRequest::Revoke {} => {
                let mut grants = self.lock_grants();
                let left: u32 = grants
                    .current
                    .take()
                    .map_or(0, |grant| grant.terms.runs().sum());

                grants.changes += 1;
                self.note("revoked", &format!("{}left={left}", self.meta_subject()));
                drop(grants);
                self.succeed(client, "revoked\n");
            }
        }
    }

    fn request_grant(&self, client: Client, terms: GrantTerms) {
        let changes = {
            let grants = self.lock_grants();

            (!grants.is_away()).then_some(grants.changes)
        };
        let Some(changes) = changes else {
            self.note("refused", "reason=grant-exists");
            return self.refuse(client, Refusal::GrantExists);
        };

        if !self.check_terms(client, &terms) {
            return;
        }

        // One look for the prompt and the starts, since the session can change it meanwhile.
        let git = self.jobs.has_git();
        let answer = if terms.is_empty() {
            Ok(())
        } else {
            self.ask_grant(client, &terms, git)
        };
        let mut grants = self.lock_grants();
        // Also refuses over a grant for a user who is away that came meanwhile.
        let decision = if grants.changes == changes {
            answer
        } else {
            answer.and(Err(Refusal::GrantCancelled))
        };
        let kind = if terms.is_empty() && decision.is_ok() {
            "unasked"
        } else {
            self.outcome(decision)
        };

        for line in terms.log_lines() {
            self.note(kind, &format!("{}grant {line}", self.meta_subject()));
        }

        if let Err(refusal) = decision {
            drop(grants);
            return self.refuse(client, refusal);
        }

        let minutes = terms.minutes;

        grants.changes += 1;
        grants.current = Some(Grant {
            until: boottime() + Duration::from_secs(u64::from(minutes) * 60),
            git,
            terms,
        });
        drop(grants);

        self.succeed(client, &format!("granted for {minutes} minutes\n"));
    }

    /// Whether the user can be asked for `terms`; tells the client when not.
    fn check_terms(&self, client: Client, terms: &GrantTerms) -> bool {
        let GrantTerms {
            reason,
            commands,
            jobs,
            ..
        } = terms;

        if !valid_reason(reason) {
            self.invalid(client, Refusal::Reason, "");
            return false;
        }

        if !terms.is_within_limits() {
            self.invalid(client, Refusal::Grant, "");
            return false;
        }

        if self.meta.is_some() && !jobs.is_empty() {
            self.refuse_meta_job(client);
            return false;
        }

        if !jobs.iter().all(|job| task::is_name(job.name.as_bytes())) {
            self.invalid(client, Refusal::Name, "");
            return false;
        }

        // Last, so that no refusal above tells the jail whether a host path exists.
        commands
            .iter()
            .map(|c| (&c.cmd, &c.cwd))
            .chain(jobs.iter().map(|j| (&j.cmd, &j.cwd)))
            .all(|(cmd, cwd)| self.check_real(client, cmd, cwd, reason))
    }

    fn ask_grant(&self, client: Client, terms: &GrantTerms, git: bool) -> Result<(), Refusal> {
        let answer = self.prompt.ask_whole(
            Instant::now() + self.prompt.timeout(),
            &["--title=Claude approval ahead", "--width=760", "--no-wrap"],
            &self.grant_text(terms, git),
            &|| !gone(client.conn),
        );

        self.judge(client, answer).map_err(|refusal| match refusal {
            Refusal::NoTerminal => Refusal::GrantUnshown,
            refusal => refusal,
        })
    }

    // Refuses a path through a symlink like one outside, since the jail can lead it past any host
    // path. The clients name their directory by the real path.
    fn check_real(&self, client: Client, cmd: &str, cwd: &str, reason: &str) -> bool {
        let Some((_, real)) = self.check(client, cmd, cwd, reason) else {
            return false;
        };
        let is_real = real == cwd;

        if !is_real {
            self.invalid(client, Refusal::CwdOutside, cmd);
        }

        is_real
    }

    fn grant_text(&self, terms: &GrantTerms, git: bool) -> String {
        let GrantTerms {
            mode,
            minutes,
            reason,
            commands,
            jobs,
        } = terms;
        let run = format!(
            "run these commands on the host as {} (sudo = root, no password)",
            self.user
        );
        let start = "start these jobs, which outlive the session,";
        let asked = match (commands.is_empty(), jobs.is_empty()) {
            (_, true) => run,
            (true, false) => start.into(),
            (false, false) => format!("{run} and to {start}"),
        };
        let sentence = format!(
            "{} asks to {asked} without asking again, for {} h {} min after you approve:",
            self.name_jail(),
            minutes / 60,
            minutes % 60
        );
        let mut blocks = vec![wrap_words(&sentence, WRAP)];

        for (i, GrantCommand { cmd, cwd, runs }) in commands.iter().enumerate() {
            blocks.push(format!(
                "Command {} of {}, runs: {runs}\n{}\ncwd:\n{}",
                i + 1,
                commands.len(),
                wrap(cmd),
                wrap(cwd)
            ));
        }

        blocks.extend(self.job_blocks(jobs, git));
        blocks.push(wrap_words(
            "Each runs in a directory the session can write. Files it reads there can change \
             after you approve.",
            WRAP,
        ));

        if commands
            .iter()
            .any(|c| c.cmd.contains("nixos-rebuild") || c.cmd.contains("--sudo"))
        {
            blocks.push(wrap_words(
                "Builds and activates as root whatever that branch holds then, including commits \
                 these sessions push after you approve.",
                WRAP,
            ));
        }

        blocks.push(format!(
            "Unchecked reason from the session:\n{}",
            wrap(reason)
        ));
        blocks.push(self.list_writable());
        // Last, since the terminal takes a yes only at the end of the text.
        blocks.push(
            match mode {
                Mode::Attended => "Everything else still asks.",
                Mode::Away => "Everything else is refused until /back.",
            }
            .into(),
        );

        blocks.join("\n\n")
    }

    fn job_blocks(&self, jobs: &[GrantJob], git: bool) -> impl Iterator<Item = String> {
        let (warning, rights) = self.jobs.rights(git);
        let warning = if warning.is_empty() {
            String::new()
        } else {
            format!("{}\n", wrap_words(warning.trim_start(), WRAP))
        };

        jobs.iter().enumerate().map(move |(i, job)| {
            format!(
                "Job {} of {}, runs: {}\n{}\n{}\n{warning}{rights}",
                i + 1,
                jobs.len(),
                job.runs,
                wrap(&job.cmd),
                self.jobs.place(&job.name, &job.cwd)
            )
        })
    }
}

/// The directory `cwd`, or `None` when there is none any more or the jail has put a symlink in its
/// place since the approval.
fn open_granted(cwd: &str) -> Option<File> {
    open_dir(cwd)
        .ok()
        .filter(|dir| opened_path(dir).is_ok_and(|real| real == Path::new(cwd)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_allows_its_command_or_job_only_before_the_deadline() {
        let command = HostCommand {
            cmd: "true".into(),
            cwd: "/".into(),
            reason: String::new(),
        };
        let mut grant = Grant {
            until: Duration::from_secs(60),
            git: false,
            terms: GrantTerms {
                mode: Mode::Attended,
                minutes: 1,
                reason: String::new(),
                commands: vec![GrantCommand {
                    cmd: "true".into(),
                    cwd: "/".into(),
                    runs: 1,
                }],
                jobs: vec![GrantJob {
                    name: "train".into(),
                    cmd: "true".into(),
                    cwd: "/".into(),
                    runs: 1,
                }],
            },
        };

        assert!(grant.find(&command, Duration::from_secs(60)).is_none());
        assert!(grant.find(&command, Duration::from_secs(59)).is_some());

        for (seconds, allowed) in [(60, false), (59, true)] {
            let now = Duration::from_secs(seconds);

            assert_eq!(grant.find_job("train", &command, now).is_some(), allowed);
        }
    }
}
