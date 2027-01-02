//! Keeps this machine's days and tasks on the service equal to the local ones, and copies of the
//! other machines' days here.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use usage_format::{DayFile, DayName, Index, Int53, Machine, Sha256Hex, utc_date};

use crate::accounts::Labels;
use crate::files;
use crate::limits;
use crate::service::{BaseUrl, Failure, Service, Token};
use crate::sync_record::{SyncRecord, SyncState};
use crate::task_names;
use crate::usage_dir::{DOWNLOADED, DayDir, UsageDir};

const MAX_PEERS: usize = 15;
const MAX_UPLOADS: usize = 40;
const MAX_DOWNLOADS: usize = 40;
const BUDGET: Duration = Duration::from_secs(120);

struct Sync<'a> {
    usage: &'a UsageDir,
    service: Service,
    now: Int53,
    record: SyncRecord,
    problems: Vec<String>,
    has_local_failure: bool,
}

/// Syncs with the service at `url` and records the outcome. Whatever goes wrong is named in one
/// line on stderr and tried again by the next sync.
pub fn sync(usage: &UsageDir, url: BaseUrl, token_file: &Path, now: Int53) {
    let mut problems = Vec::new();
    let record = SyncRecord::read(&usage.sync()).unwrap_or_else(|e| {
        problems.push(format!("sync.json: {e:#}"));

        None
    });
    let mut record = record.unwrap_or_default();

    record.attempted_at = now;
    record.state = SyncState::NoToken;

    match Token::read(token_file) {
        Ok(token) => {
            let mut sync = Sync {
                usage,
                service: Service::new(url, token, BUDGET),
                now,
                record,
                problems,
                has_local_failure: false,
            };

            sync.run();

            if sync.record.state == SyncState::Ok && !sync.has_local_failure {
                sync.record.succeeded_at = Some(now);
            }

            (record, problems) = (sync.record, sync.problems);
        }
        Err(e) => problems.push(e.to_string()),
    }

    if let Err(e) = record.write(&usage.sync()) {
        problems.push(format!("writing sync.json: {e:#}"));
    }

    if let Some((first, more)) = problems.split_first() {
        let more = match more.len() {
            0 => String::new(),
            count => format!(" (and {count} more)"),
        };

        eprintln!("claude-gateway-stats: sync: {first}{more}");
    }
}

impl Sync<'_> {
    fn run(&mut self) {
        self.record.state = SyncState::Ok;

        let index = match self.service.index() {
            Ok(index) => index,
            Err(e) => {
                self.record.state = match &e {
                    Failure::Refused(status) if matches!(status.as_u16(), 401 | 403) => {
                        SyncState::Refused
                    }
                    Failure::Refused(_) | Failure::Unreachable(_) => SyncState::Unreachable,
                };
                self.problems.push(e.to_string());

                return;
            }
        };

        if let Err(e) = self.exchange(&index) {
            self.record.state = SyncState::Unreachable;
            self.problems.push(format!("{e:#}"));
        }
    }

    /// Sends and fetches what differs. An error ends the sync, all else is a problem of one day or
    /// machine.
    fn exchange(&mut self, index: &Index) -> Result<()> {
        let peers = self.accept_machines(index)?;

        self.put_limits()?;
        self.put_days(index)?;
        self.get_days(index, &peers)?;
        self.put_tasks()
    }

    /// Takes over the last pushes of this machine and of the others, up to the most peers, where
    /// those already known go first. Copies of machines that the service no longer has make room for
    /// them, the longest silent first. Returns the others.
    fn accept_machines(&mut self, index: &Index) -> Result<BTreeSet<Machine>> {
        let known = self.usage.peers()?;
        let mut others: Vec<&Machine> = index.machines.keys().collect();

        others.retain(|machine| **machine != index.caller);
        others.sort_by_key(|machine| !known.contains(machine));

        if others.len() > MAX_PEERS {
            self.problems
                .push(format!("more than {MAX_PEERS} other machines"));
            others.truncate(MAX_PEERS);
        }

        let mut peers: BTreeSet<Machine> = others.into_iter().cloned().collect();
        let mut gone: Vec<Machine> = known.difference(&peers).cloned().collect();

        gone.sort_by_key(|machine| Reverse(self.record.last_push.get(machine).copied()));

        for machine in gone.split_off((MAX_PEERS - peers.len()).min(gone.len())) {
            match self.usage.peer(&machine).remove() {
                Ok(()) => eprintln!(
                    "claude-gateway-stats: sync: removed the copies of {machine}, which the service no longer has"
                ),
                Err(e) => {
                    self.local_failure(&format!("removing the copies of {machine}"), &e);
                    gone.push(machine);
                }
            }
        }

        peers.retain(|peer| match self.usage.peer(peer).create() {
            Ok(()) => true,
            Err(e) => {
                self.local_failure(&format!("the directory of {peer}"), &e);

                false
            }
        });

        let last_push = &mut self.record.last_push;

        last_push.retain(|machine, _| gone.contains(machine));
        last_push.extend(
            index
                .machines
                .iter()
                .filter(|(machine, _)| **machine == index.caller || peers.contains(machine))
                .map(|(machine, stored)| (machine.clone(), stored.last_push)),
        );

        Ok(peers)
    }

    fn put_limits(&mut self) -> Result<()> {
        let report = Labels::read(&self.usage.accounts())
            .and_then(|labels| limits::report(&self.usage.limits(), &labels, self.now));

        match report {
            Ok(None) => Ok(()),
            Ok(Some(report)) => {
                let sent = self.service.put_limits(&serde_json::to_vec(&report)?);

                self.unless_refused(sent, "the limits").map(|_| ())
            }
            Err(e) => {
                self.has_local_failure = true;
                self.problems.push(format!("limits.json: {e:#}"));

                Ok(())
            }
        }
    }

    fn put_days(&mut self, index: &Index) -> Result<()> {
        let stored = index.machines.get(&index.caller).map(|stored| &stored.days);

        self.put_differing(
            &self.usage.local(),
            stored,
            |record| &mut record.refused_days,
            "the day",
            Service::put_day,
        )
    }

    /// Sends the days and the names of this machine's tasks. A service that knows no tasks gets
    /// them once it does.
    fn put_tasks(&mut self) -> Result<()> {
        let index = match self.service.task_index() {
            Ok(Some(index)) => index,
            Ok(None) => return Ok(()),
            Err(e) => return self.unless_refused(Err(e), "the task index").map(|_| ()),
        };

        self.put_differing(
            &self.usage.tasks(),
            Some(&index.days),
            |record| &mut record.refused_task_days,
            "the tasks of",
            Service::put_task_day,
        )?;

        match task_names::read(self.usage) {
            Ok(names) if names.names().is_empty() => Ok(()),
            Ok(names) => {
                let sent = self.service.put_task_names(&serde_json::to_vec(&names)?);

                self.unless_refused(sent, "the names of the tasks")
                    .map(|_| ())
            }
            Err(e) => {
                self.has_local_failure = true;
                self.problems.push(format!("task-names.json: {e:#}"));

                Ok(())
            }
        }
    }

    /// Uploads with `put` the days of `local` that are not or differently in `stored`: the newest
    /// first, but after all others those refused before, which `refused_in` finds in the record, so
    /// that they cannot use up every upload.
    fn put_differing(
        &mut self,
        local: &DayDir,
        stored: Option<&BTreeMap<DayName, Sha256Hex>>,
        refused_in: fn(&mut SyncRecord) -> &mut BTreeSet<DayName>,
        what: &str,
        put: fn(&Service, DayName, &[u8]) -> Result<(), Failure>,
    ) -> Result<()> {
        let mut differing = Vec::new();

        for day in local.days()? {
            let stored = stored.and_then(|days| days.get(&day));

            // A file that cannot be read counts as different; the upload then names the reason.
            if !local.hash(day).is_ok_and(|hash| hash.as_ref() == stored) {
                differing.push(day);
            }
        }

        let refused = refused_in(&mut self.record);

        refused.retain(|day| differing.contains(day));
        differing.sort_by_key(|day| (refused.contains(day), Reverse(*day)));

        for day in differing.into_iter().take(MAX_UPLOADS) {
            let name = format!("{what} {day}");
            let json = match fs::read(local.path(day)) {
                Ok(json) => json,
                Err(e) => {
                    self.local_failure(&name, &e);
                    continue;
                }
            };
            let sent = put(&self.service, day, &json);
            let taken = self.unless_refused(sent, &name)?;
            let refused = refused_in(&mut self.record);

            if taken {
                refused.remove(&day);
            } else {
                refused.insert(day);
            }
        }

        Ok(())
    }

    /// Downloads this machine's days that exist only on the service, then the others' days that
    /// differ from their copies, the newest first.
    fn get_days(&mut self, index: &Index, peers: &BTreeSet<Machine>) -> Result<()> {
        let today = utc_date(self.now);
        let mut wanted: Vec<(&Machine, DayName, &Sha256Hex)> = Vec::new();

        for (machine, stored) in &index.machines {
            let own = *machine == index.caller;

            if !own && !peers.contains(machine) {
                continue;
            }

            for (day, hash) in &stored.days {
                let copy = match self.copies(index, machine).hash(*day) {
                    Ok(copy) => copy,
                    Err(e) => {
                        self.local_failure(&format!("the copy of {day} of {machine}"), &e);
                        continue;
                    }
                };
                let missing = copy.as_ref() != Some(hash) && !(own && copy.is_some());

                if missing && day.until_tomorrow(today).is_ok() {
                    wanted.push((machine, *day, hash));
                }
            }
        }

        wanted.sort_by_key(|(machine, day, _)| (**machine != index.caller, Reverse(*day)));

        for (machine, day, hash) in wanted.into_iter().take(MAX_DOWNLOADS) {
            let name = format!("the day {day} of {machine}");
            let json = match self.service.day(machine, day) {
                Ok(json) => json,
                Err(e) => {
                    self.unless_refused(Err(e), &name)?;
                    continue;
                }
            };

            if let Err(e) = DayFile::parse(&json) {
                self.record.state = SyncState::Unreachable;
                self.problems.push(format!("{name}: {e}"));
                continue;
            }

            // The machine stored the day again after the index was made; the next sync gets it.
            if Sha256Hex::of(&json) != *hash {
                self.problems
                    .push(format!("{name} is not the one in the index"));
                continue;
            }

            let path = self.copies(index, machine).path(day);

            if let Err(e) = files::replace(&path, &json, Some(DOWNLOADED)) {
                self.local_failure(&name, &e);
            }
        }

        Ok(())
    }

    fn copies(&self, index: &Index, machine: &Machine) -> DayDir {
        if *machine == index.caller {
            self.usage.local()
        } else {
            self.usage.peer(machine)
        }
    }

    fn local_failure(&mut self, what: &str, e: &io::Error) {
        self.has_local_failure = true;
        self.problems.push(format!("{what}: {e}"));
    }

    /// Whether the service took a request, where a refusal is only a problem of what was sent.
    fn unless_refused(&mut self, sent: Result<(), Failure>, what: &str) -> Result<bool> {
        match sent {
            Ok(()) => Ok(true),
            Err(e @ Failure::Refused(_)) => {
                self.problems.push(format!("{what}: {e}"));

                Ok(false)
            }
            Err(e @ Failure::Unreachable(_)) => Err(e.into()),
        }
    }
}
