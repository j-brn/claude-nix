//! The steps of a launch request, from its checks over the host prompt to the start of each child.

use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use super::bind_entries::binds;
use super::checks::{Launch, Running};
use super::grant::{Approval, NOT_APPROVED};
use crate::files::private_dir;
use crate::launcher::Launcher;
use crate::request::{Entry, Refused, Reply};

impl Launcher {
    pub(crate) fn launch(&self, conn: &UnixStream, entries: &[Entry]) -> Reply {
        let launches = match self.validate(entries) {
            Ok(launches) => launches,
            Err(reply) => return reply,
        };
        let revokes = match self.spend_approval(&launches) {
            Approval::Approved => return self.start_all(&launches, since_match),
            Approval::Ask { revokes } => revokes,
            Approval::Refused => {
                let names: Vec<String> = launches.iter().map(Launch::name).collect();

                return Reply::refusing(names.iter().map(String::as_str), NOT_APPROVED);
            }
        };
        let verdicts = self.confirm(conn, &launches, revokes);
        let mut chosen = Vec::new();
        let mut refused = Vec::new();

        for (launch, verdict) in launches.into_iter().zip(verdicts) {
            match verdict {
                Ok(()) => chosen.push(launch),
                Err(reason) => refused.push(Refused {
                    repo: launch.name(),
                    reason,
                }),
            }
        }

        let mut reply = if chosen.is_empty() {
            Reply::default()
        } else {
            self.start_all(&chosen, since_prompt)
        };

        reply.refused.extend(refused);
        reply
    }

    /// Starts `launches`, unless `newcomer` names something that now runs in one of their
    /// repositories and that the decision to start them did not take into account.
    fn start_all(
        &self,
        launches: &[Launch],
        newcomer: fn(&Launch, &Running) -> Option<&'static str>,
    ) -> Reply {
        let names: Vec<String> = launches.iter().map(Launch::name).collect();
        let names = || names.iter().map(String::as_str);

        // A jail or job may have started in a repository since the first check.
        let running = match self.check_jails(launches) {
            Ok(running) => running,
            Err(reply) => return reply,
        };
        let newcomers: Vec<Option<&'static str>> = launches
            .iter()
            .zip(&running)
            .map(|(launch, running)| newcomer(launch, running))
            .collect();

        if newcomers.iter().any(Option::is_some) {
            return Reply::refusing_each(names().zip(newcomers));
        }

        if let Err(e) = private_dir(&self.run) {
            self.note("error", &format!("{}: {e}", self.run.display()));
            return Reply::refusing(names(), "runtime directory unusable");
        }

        if let Err(reason) = self.admit(launches) {
            return Reply::refusing(names(), reason);
        }

        if let Err(e) = self.spend(launches) {
            self.note("error", &format!("used briefs: {e}"));
            return Reply::refusing(names(), "could not record the briefs");
        }

        let mut reply = Reply::default();
        let mut waiting = Vec::new();

        for launch in launches {
            match self.start(launch) {
                Ok(()) => waiting.push((launch.name(), self.out_dir(&launch.session()))),
                Err(reason) => reply.refused.push(Refused {
                    repo: launch.name(),
                    reason,
                }),
            }
        }

        let deadline = Instant::now() + self.start_timeout;

        while !waiting.is_empty() {
            if let Some(units) = self.units() {
                waiting.retain(|(name, out)| {
                    let up = units.jails.iter().any(|unit| binds(unit, out));

                    if up {
                        reply.started.push(name.clone());
                    }
                    !up
                });
            }

            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }

        reply
            .refused
            .extend(waiting.into_iter().map(|(name, _)| Refused {
                repo: name,
                reason: "no jail unit appeared",
            }));

        reply
    }
}

/// A job that the prompt for `launch` did not name.
fn since_prompt(launch: &Launch, running: &Running) -> Option<&'static str> {
    running
        .jobs
        .iter()
        .any(|job| !launch.running.jobs.contains(job))
        .then_some("a job started in the repository during the prompt")
}

/// A job or a session of another task, neither of which a launch approved ahead may run beside.
fn since_match(_: &Launch, running: &Running) -> Option<&'static str> {
    if !running.jobs.is_empty() {
        Some("a job started in the repository")
    } else if !running.tasks.is_empty() {
        Some("a session of another task started in the repository")
    } else {
        None
    }
}
