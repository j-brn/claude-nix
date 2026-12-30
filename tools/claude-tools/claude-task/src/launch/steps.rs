//! The steps of a launch request, from its checks over the host prompt to the start of each child.

use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use super::bind_entries::binds;
use super::checks::Launch;
use crate::files::private_dir;
use crate::launcher::Launcher;
use crate::request::{Entry, Refused, Reply};

impl Launcher {
    pub(crate) fn launch(&self, conn: &UnixStream, entries: &[Entry]) -> Reply {
        let launches = match self.validate(entries) {
            Ok(launches) => launches,
            Err(reply) => return reply,
        };
        let verdicts = self.confirm(conn, &launches);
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
            self.start_all(&chosen)
        };

        reply.refused.extend(refused);
        reply
    }

    fn start_all(&self, launches: &[Launch]) -> Reply {
        let names: Vec<String> = launches.iter().map(Launch::name).collect();
        let names = || names.iter().map(String::as_str);

        // A jail or job may have started in a repository while the prompt was open.
        let running = match self.check_jails(launches) {
            Ok(running) => running,
            Err(reply) => return reply,
        };
        let unnamed: Vec<Option<&'static str>> = launches
            .iter()
            .zip(&running)
            .map(|(launch, running)| {
                running
                    .jobs
                    .iter()
                    .any(|job| !launch.running.jobs.contains(job))
                    .then_some("a job started in the repository during the prompt")
            })
            .collect();

        if unnamed.iter().any(Option::is_some) {
            return Reply::refusing_each(names().zip(unnamed));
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
