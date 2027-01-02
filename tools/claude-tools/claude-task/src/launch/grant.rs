//! Launches that the user approves ahead.

use std::collections::BTreeMap;
use std::os::unix::net::UnixStream;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use host_prompt::Answer;
use host_service::{boottime, json_string, wrap_words};

use super::checks::Launch;
use super::confirm::{OPTIONS, REVOKED, SHARED, label, new_text, readable_text, rights_text};
use crate::launcher::Launcher;
use crate::request::{GrantEntry, GrantRequest, Mode, Reply};

const MAX_LAUNCHES: usize = 8;
const MAX_MINUTES: u32 = 1440;
// The width of the other rows of the prompt.
const WRAP: usize = 71;
const INDENT: &str = "      ";

const LIMITS: &str =
    "a grant takes 1 to 1440 minutes and at most 8 launches with a count of 1 to 9";
const EXISTS: &str = "there is an away approval already; revoke it first";
const UNSHOWN: &str = "undecided, no terminal could answer the prompt in time, or none could show \
                       it and no dialog could show it whole";
pub(super) const NOT_APPROVED: &str = "not approved ahead";

/// The approval of a task's launches, if it has one.
#[derive(Default)]
pub(crate) struct Grants {
    // From the user's yes until the revoke, also past its deadline.
    current: Option<Grant>,
    revokes: u64,
}

/// The launches that start without a prompt until a deadline.
struct Grant {
    mode: Mode,
    // As `boottime` counts.
    until: Duration,
    launches: Vec<GrantEntry>,
}

/// What the approval says about a launch request.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Approval {
    /// It covers the whole request, whose counts are spent.
    Approved,
    /// The user decides, unless a revoke comes after the first `revokes`.
    Ask {
        revokes: u64,
    },
    Refused,
}

impl Grant {
    /// The approval of `request`, whose minutes count from `now`.
    fn new(request: GrantRequest, now: Duration) -> Self {
        Self {
            mode: request.mode,
            until: now + Duration::from_secs(u64::from(request.minutes) * 60),
            launches: request.launches,
        }
    }

    /// Spends one start of the entry of each of `launches`, or nothing unless all have one left and
    /// neither a job nor a session of another task runs in their repositories.
    fn spend(&mut self, launches: &[Launch], now: Duration) -> bool {
        let found: Option<Vec<usize>> = launches
            .iter()
            .map(|launch| {
                self.launches.iter().position(|entry| {
                    now < self.until
                        && launch.running.jobs.is_empty()
                        && launch.running.tasks.is_empty()
                        && entry.count > 0
                        && entry.repo == launch.repo.path
                        && entry.line.as_deref() == launch.line
                        && entry.preset.as_deref() == launch.preset
                })
            })
            .collect();

        let Some(found) = found else {
            return false;
        };

        // A request names no session twice, so each entry is found once at most.
        for entry in found {
            self.launches[entry].count -= 1;
        }

        true
    }
}

impl Grants {
    /// What the approval says about `launches` at the time `now`; a yes has spent their counts.
    fn spend_approval(&mut self, launches: &[Launch], now: Duration) -> Approval {
        let mode = match &mut self.current {
            None => Mode::Attended,
            Some(grant) => {
                if grant.spend(launches, now) {
                    return Approval::Approved;
                }

                grant.mode
            }
        };

        match mode {
            Mode::Attended => Approval::Ask {
                revokes: self.revokes,
            },
            Mode::Away => Approval::Refused,
        }
    }

    /// The number of revokes so far, or why no new approval may take the place of the current one.
    fn replaceable(&self) -> Result<u64, &'static str> {
        if matches!(&self.current, Some(grant) if grant.mode == Mode::Away) {
            return Err(EXISTS);
        }

        Ok(self.revokes)
    }
}

impl Launcher {
    fn lock_grants(&self) -> MutexGuard<'_, Grants> {
        self.grants
            .lock()
            .expect("nothing panics holding the grants")
    }

    /// Whether a revoke came after the first `revokes`.
    pub(super) fn is_revoked(&self, revokes: u64) -> bool {
        self.lock_grants().revokes != revokes
    }

    /// Whether `launches` may start without a prompt, which spends their counts.
    pub(super) fn spend_approval(&self, launches: &[Launch]) -> Approval {
        let approval = self.lock_grants().spend_approval(launches, boottime());

        if approval == Approval::Approved {
            let names: Vec<String> = launches.iter().map(Launch::name).collect();

            self.note(
                "granted",
                &format!("repos={}", json_string(&names.join(" "))),
            );
        }

        approval
    }

    /// Asks the user to approve the launches of `request` ahead.
    pub(crate) fn grant(&self, conn: &UnixStream, request: GrantRequest) -> Reply {
        let subject = format!(
            "grant mode={} minutes={} launches={}",
            match request.mode {
                Mode::Attended => "attended",
                Mode::Away => "away",
            },
            request.minutes,
            json_string(
                &request
                    .launches
                    .iter()
                    .map(|entry| self.entry_row(entry))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        );
        let kind = if request.launches.is_empty() {
            "unasked"
        } else {
            "allowed"
        };

        match self.store_grant(conn, request) {
            Ok(()) => {
                self.note(kind, &subject);

                Reply::started("grant")
            }
            Err(reply) => {
                for refused in &reply.refused {
                    self.note(
                        "refused",
                        &format!(
                            "{subject} repo={} reason={}",
                            json_string(&refused.repo),
                            json_string(refused.reason)
                        ),
                    );
                }

                reply
            }
        }
    }

    /// Ends the approval and cancels every prompt that is open.
    pub(crate) fn revoke(&self) -> Reply {
        let mut grants = self.lock_grants();
        let left: u32 = grants.current.take().map_or(0, |grant| {
            grant.launches.iter().map(|entry| entry.count).sum()
        });

        grants.revokes += 1;
        drop(grants);
        self.note("revoked", &format!("left={left}"));

        Reply::started("revoke")
    }

    fn store_grant(&self, conn: &UnixStream, request: GrantRequest) -> Result<(), Reply> {
        let revokes = self
            .lock_grants()
            .replaceable()
            .map_err(Reply::unattributed)?;

        if !(1..=MAX_MINUTES).contains(&request.minutes)
            || request.launches.len() > MAX_LAUNCHES
            || !request
                .launches
                .iter()
                .all(|entry| (1..=9).contains(&entry.count))
        {
            return Err(Reply::unattributed(LIMITS));
        }

        let new = self.validate_grant(&request.launches)?;

        // Without an entry nothing is allowed that was not before.
        if !request.launches.is_empty() {
            self.ask_grant(conn, &request, &new, revokes)
                .map_err(Reply::unattributed)?;
        }

        let mut grants = self.lock_grants();

        if grants.replaceable().map_err(Reply::unattributed)? != revokes {
            return Err(Reply::unattributed(REVOKED));
        }

        grants.current = Some(Grant::new(request, boottime()));

        Ok(())
    }

    fn ask_grant(
        &self,
        conn: &UnixStream,
        request: &GrantRequest,
        new: &[bool],
        revokes: u64,
    ) -> Result<(), &'static str> {
        let answer = self.prompt.ask_whole(
            Instant::now() + self.prompt.timeout(),
            &OPTIONS,
            &self.grant_text(request, new),
            &|| self.waits(conn, revokes),
        );

        match answer {
            Answer::Allowed if self.waits(conn, revokes) => Ok(()),
            Answer::NoTerminal if !self.is_revoked(revokes) => Err(UNSHOWN),
            answer => Err(self.refusal(conn, revokes, answer)),
        }
    }

    fn entry_row(&self, entry: &GrantEntry) -> String {
        format!(
            "{} x {} (preset {})",
            entry.count,
            entry.name(),
            self.inherited.preset(entry.preset.as_deref())
        )
    }

    /// The question about the entries of `request`, of which `new` says whose repository is new.
    fn grant_text(&self, request: &GrantRequest, new: &[bool]) -> String {
        let name = self.given_name();
        let asks = format!(
            "Meta orchestrator {} asks to start these child sessions without asking again, for \
             {} h {} min after you approve:",
            label(&self.task, name.as_deref()),
            request.minutes / 60,
            request.minutes % 60
        );
        let rows: String = request
            .launches
            .iter()
            .zip(new)
            .map(|(entry, &new)| {
                let row = self.entry_row(entry) + if new { " new" } else { "" };

                hanging(&row) + "\n"
            })
            .collect();
        let repos: BTreeMap<&str, bool> = request
            .launches
            .iter()
            .zip(new)
            .map(|(entry, &new)| (entry.repo.as_str(), new))
            .collect();

        let rest = match request.mode {
            Mode::Attended => {
                "Everything else still asks, and so does a listed launch while a job or a session \
                 of another task runs in its repository."
            }
            Mode::Away => {
                "Everything else is refused until /back, and so is a listed launch while a job or \
                 a session of another task runs in its repository."
            }
        };

        format!(
            "{asks}\n\n\
             {rows}\n\
             {briefs}\n\n\
             {rights}\
             {new}\
             {SHARED}\n\
             {readable}\n\n\
             {rest}",
            asks = wrap_words(&asks, WRAP),
            briefs = wrap_words(
                "The briefs are not shown here. Each child follows whatever brief the session \
                 gives it, also one it writes after you approve.",
                WRAP
            ),
            rights = rights_text(self.inherited.has_gpu()),
            new = new_text(repos.values().filter(|&&new| new).count(), repos.len()),
            readable = readable_text(
                self.members().iter().map(|repo| hanging(&repo.path)),
                name.as_deref().unwrap_or(&self.task)
            ),
            rest = wrap_words(rest, WRAP),
        )
    }
}

/// `text` in rows that fit the prompt also below an indent of two, all but the first indented so
/// far that none reads as an entry of its own.
fn hanging(text: &str) -> String {
    wrap_words(text, WRAP - INDENT.len()).replace('\n', &format!("\n{INDENT}"))
}

#[cfg(test)]
mod tests {
    use super::super::checks::Running;
    use super::*;
    use crate::resolve::Repo;

    #[test]
    fn an_approval_covers_its_launch_only_before_the_deadline() {
        let launches = [Launch {
            repo: Repo {
                path: "/c/app".into(),
                slug: "app".into(),
            },
            line: None,
            preset: None,
            new: false,
            brief_name: "brief-1.md",
            brief_path: String::new(),
            running: Running::default(),
        }];

        for (mode, late) in [
            (Mode::Attended, Approval::Ask { revokes: 3 }),
            (Mode::Away, Approval::Refused),
        ] {
            let mut grants = Grants {
                current: Some(Grant::new(
                    GrantRequest {
                        mode,
                        minutes: 90,
                        launches: vec![GrantEntry {
                            repo: "/c/app".into(),
                            line: None,
                            preset: None,
                            count: 1,
                        }],
                    },
                    Duration::from_secs(1000),
                )),
                revokes: 3,
            };

            assert_eq!(
                grants.spend_approval(&launches, Duration::from_secs(6400)),
                late
            );
            assert_eq!(
                grants.spend_approval(&launches, Duration::from_secs(6399)),
                Approval::Approved
            );
            assert_eq!(
                grants.spend_approval(&launches, Duration::from_secs(6399)),
                late
            );
        }
    }

    #[test]
    fn a_long_path_hangs_below_its_first_row() {
        let path = format!("/c/{}", "a".repeat(100));

        assert_eq!(hanging("/c/app"), "/c/app");
        assert_eq!(
            hanging(&path),
            format!("/c/{}\n      {}", "a".repeat(62), "a".repeat(38))
        );
    }
}
