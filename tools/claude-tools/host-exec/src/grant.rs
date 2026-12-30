//! Commands that the user approves ahead, for a run without them.

use std::fs::File;
use std::path::Path;
use std::process::Child;
use std::sync::MutexGuard;
use std::time::{Duration, Instant, UNIX_EPOCH};

use host_service::{boottime, gone, json_string, wrap_words};

use crate::broker::{Broker, Client};
use crate::cwd::{open_dir, opened_path};
use crate::request::{
    GrantCommand, GrantRequest, HostCommand, Refusal, WRAP, valid_reason, validate, wrap,
};

const MAX_COMMANDS: usize = 4;

/// The grant of a session, if it has one.
#[derive(Default)]
pub(crate) struct Grants {
    // From the user's yes until the revoke, also past its deadline.
    current: Option<Grant>,
    // Counts grants and revokes, so that a request notices one that came before its answer.
    changes: u64,
}

/// The commands that run without a prompt until a deadline.
struct Grant {
    // As `boottime` counts.
    until: Duration,
    commands: Vec<GrantCommand>,
}

impl Grant {
    /// The entry that allows `command` at the time `now`.
    fn find(&mut self, command: &HostCommand, now: Duration) -> Option<&mut GrantCommand> {
        self.commands.iter_mut().find(|granted| {
            now < self.until
                && granted.runs > 0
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

    /// Whether there is a grant, whose deadline may have passed.
    pub(crate) fn has_grant(&self) -> bool {
        self.lock_grants().current.is_some()
    }

    /// Refuses `cmd` in `cwd` without a prompt, since the grant does not allow it.
    pub(crate) fn refuse_ungranted(&self, client: Client, cmd: &str, cwd: &str) {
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

    /// Starts `command` when the grant has a run of it left. Its directory has to be named by the real
    /// path. Without such a run nothing looks at the filesystem, and every refusal of a valid command
    /// reads the same, so that the jail cannot probe host paths unseen.
    pub(crate) fn start_granted(&self, client: Client, command: &HostCommand) -> Option<Child> {
        let HostCommand { cmd, cwd, reason } = command;

        if let Err(refusal) = validate(cmd, cwd, reason) {
            self.invalid(client, refusal, cmd);
            return None;
        }

        // Held until the command has started, so that none starts after a revoke was confirmed.
        let mut grants = self.lock_grants();
        let found = grants
            .current
            .as_mut()
            .and_then(|grant| grant.find(command, boottime()))
            .and_then(|granted| Some((granted, open_granted(cwd)?)));

        let Some((granted, dir)) = found else {
            drop(grants);
            self.refuse_ungranted(client, cmd, cwd);
            return None;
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

        // Nobody is there to unlock the vault, so a command that finds it locked must not wait.
        let unlock_until = UNIX_EPOCH.elapsed().unwrap_or_default();

        self.run_bash(client, cmd, &dir, unlock_until, None)
    }

    /// Answers `request`; the caller has refused all but a revoke while a prompt is open.
    pub(crate) fn answer_grant(&self, client: Client, request: GrantRequest) {
        match request {
            GrantRequest::Request {
                minutes,
                reason,
                commands,
            } => self.request_grant(client, minutes, &reason, commands),
            GrantRequest::Revoke {} => {
                let mut grants = self.lock_grants();
                let left: u32 = grants
                    .current
                    .take()
                    .map_or(0, |grant| grant.commands.iter().map(|c| c.runs).sum());

                grants.changes += 1;
                self.note("revoked", &format!("{}left={left}", self.meta_subject()));
                drop(grants);
                self.succeed(client, "revoked\n");
            }
        }
    }

    fn request_grant(
        &self,
        client: Client,
        minutes: u32,
        reason: &str,
        commands: Vec<GrantCommand>,
    ) {
        let changes = {
            let grants = self.lock_grants();

            grants.current.is_none().then_some(grants.changes)
        };
        let Some(changes) = changes else {
            self.note("refused", "reason=grant-exists");
            return self.refuse(client, Refusal::GrantExists);
        };

        if !valid_reason(reason) {
            return self.invalid(client, Refusal::Reason, "");
        }

        if !(1..=1440).contains(&minutes)
            || commands.len() > MAX_COMMANDS
            || commands.iter().enumerate().any(|(i, c)| {
                !(1..=9).contains(&c.runs)
                    || commands[..i]
                        .iter()
                        .any(|other| other.cmd == c.cmd && other.cwd == c.cwd)
            })
        {
            return self.invalid(client, Refusal::Grant, "");
        }

        // Last, so that no refusal above tells the jail whether a host path exists.
        if !commands.iter().all(|c| self.check_real(client, c, reason)) {
            return;
        }

        let answer = if commands.is_empty() {
            Ok(())
        } else {
            self.ask_grant(client, minutes, reason, &commands)
        };
        let mut grants = self.lock_grants();
        let decision = if grants.changes == changes {
            answer
        } else {
            answer.and(Err(Refusal::GrantCancelled))
        };
        let kind = if commands.is_empty() && decision.is_ok() {
            "unasked"
        } else {
            self.outcome(decision)
        };

        self.note_grant(kind, minutes, reason, &commands);

        if let Err(refusal) = decision {
            drop(grants);
            return self.refuse(client, refusal);
        }

        grants.changes += 1;
        grants.current = Some(Grant {
            until: boottime() + Duration::from_secs(u64::from(minutes) * 60),
            commands,
        });
        drop(grants);

        self.succeed(client, &format!("granted for {minutes} minutes\n"));
    }

    fn ask_grant(
        &self,
        client: Client,
        minutes: u32,
        reason: &str,
        commands: &[GrantCommand],
    ) -> Result<(), Refusal> {
        let answer = self.prompt.ask_whole(
            Instant::now() + self.prompt.timeout(),
            &["--title=Claude away grant", "--width=760", "--no-wrap"],
            &self.grant_text(minutes, reason, commands),
            &|| !gone(client.conn),
        );

        self.judge(client, answer).map_err(|refusal| match refusal {
            Refusal::NoTerminal => Refusal::GrantUnshown,
            refusal => refusal,
        })
    }

    // Refuses a path through a symlink like one outside, since the jail can lead it past any host
    // path. `host-run` names its directory by the real path.
    fn check_real(&self, client: Client, command: &GrantCommand, reason: &str) -> bool {
        let Some((_, real)) = self.check(client, &command.cmd, &command.cwd, reason) else {
            return false;
        };
        let is_real = real == command.cwd;

        if !is_real {
            self.invalid(client, Refusal::CwdOutside, &command.cmd);
        }

        is_real
    }

    fn grant_text(&self, minutes: u32, reason: &str, commands: &[GrantCommand]) -> String {
        let sentence = format!(
            "{} asks to run these commands on the host as {} (sudo = root, no password) without \
             asking again, for {} h {} min after you approve:",
            self.name_jail(),
            self.user,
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

        blocks.join("\n\n")
    }

    fn note_grant(&self, kind: &str, minutes: u32, reason: &str, commands: &[GrantCommand]) {
        let subject = format!("{}grant", self.meta_subject());

        self.note(
            kind,
            &format!(
                "{subject} minutes={minutes} commands={} reason={}",
                commands.len(),
                json_string(reason)
            ),
        );

        for GrantCommand { cmd, cwd, runs } in commands {
            self.note(
                kind,
                &format!(
                    "{subject} runs={runs} cwd={} cmd={}",
                    json_string(cwd),
                    json_string(cmd)
                ),
            );
        }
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
    fn an_entry_allows_its_command_only_before_the_deadline() {
        let command = HostCommand {
            cmd: "true".into(),
            cwd: "/".into(),
            reason: String::new(),
        };
        let mut grant = Grant {
            until: Duration::from_secs(60),
            commands: vec![GrantCommand {
                cmd: "true".into(),
                cwd: "/".into(),
                runs: 1,
            }],
        };

        assert!(grant.find(&command, Duration::from_secs(60)).is_none());
        assert!(grant.find(&command, Duration::from_secs(59)).is_some());
    }
}
