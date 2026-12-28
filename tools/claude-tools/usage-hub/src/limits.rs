//! The latest limits report of every machine.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use usage_format::{Account, Int53, Limit, LimitsReport, Machine};

use crate::files::{self, Replacement, StoreError};

const MAX_AGE_SECONDS: u64 = 20 * 60;

struct Received {
    at: Int53,
    report: LimitsReport,
}

/// The files `<machine>.json` of one directory and their content, which change together.
pub struct Limits {
    dir: PathBuf,
    reports: Mutex<BTreeMap<Machine, Received>>,
}

impl Limits {
    /// Loads the reports in `dir`, except those of a machine that `has_token` refuses.
    pub fn open(dir: PathBuf, has_token: impl Fn(&Machine) -> bool) -> io::Result<Self> {
        let mut reports: BTreeMap<_, _> = files::load(&dir, |name, bytes, at| {
            let report = LimitsReport::parse(bytes)?;

            Ok((Machine::new(name)?, Received { at, report }))
        })?
        .into_iter()
        .collect();

        reports.retain(|machine, _| has_token(machine));

        Ok(Self {
            dir,
            reports: Mutex::new(reports),
        })
    }

    /// Validates `bytes` and stores them as the report of `machine`.
    pub fn put(&self, machine: &Machine, bytes: &[u8]) -> Result<(), StoreError> {
        let report = LimitsReport::parse(bytes)?;
        let replacement = Replacement::write(&self.dir, machine.as_str(), bytes)?;
        let mut reports = self.lock();

        replacement.publish()?;

        // Read under the lock, so that a later push never gets an earlier time.
        let at = SystemTime::now().into();

        reports.insert(machine.clone(), Received { at, report });

        Ok(())
    }

    /// When each machine sent its report.
    pub fn received(&self) -> BTreeMap<Machine, Int53> {
        self.lock()
            .iter()
            .map(|(machine, received)| (machine.clone(), received.at))
            .collect()
    }

    /// The limits of each account at `now`.
    pub fn current(&self, now: Int53) -> BTreeMap<Account, Vec<Limit>> {
        newest(self.lock().values(), now)
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<Machine, Received>> {
        self.reports
            .lock()
            .expect("no holder of the reports panics")
    }
}

fn newest<'a>(
    reports: impl Iterator<Item = &'a Received>,
    now: Int53,
) -> BTreeMap<Account, Vec<Limit>> {
    let mut fresh: Vec<_> = reports
        .map(|received| {
            // A clock that runs ahead must not keep a report fresh after its machine is gone.
            let fetched_at = received.report.fetched_at().min(received.at).min(now);

            (fetched_at, &received.report)
        })
        .filter(|(fetched_at, _)| u64::from(now) - u64::from(*fetched_at) <= MAX_AGE_SECONDS)
        .collect();
    let mut current = BTreeMap::new();

    fresh.sort_by_key(|(fetched_at, _)| *fetched_at);

    for (_, report) in fresh {
        let mut accounts: BTreeMap<Account, Vec<Limit>> = BTreeMap::new();

        for entry in report.accounts() {
            accounts
                .entry(entry.account.clone())
                .or_default()
                .extend_from_slice(&entry.limits);
        }

        current.extend(accounts);
    }

    current
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn time(seconds: u64) -> Int53 {
        Int53::try_from(seconds).unwrap()
    }

    fn received(at: u64, fetched_at: u64, accounts: &[(&str, u16)]) -> Received {
        let accounts: Vec<String> = accounts
            .iter()
            .map(|(account, percent)| {
                format!(
                    r#"{{"account":"{account}","limits":[{{"name":"week","percent":{percent},"resets_at":null}}]}}"#
                )
            })
            .collect();
        let json = format!(
            r#"{{"fetched_at":{fetched_at},"accounts":[{}]}}"#,
            accounts.join(",")
        );

        Received {
            at: time(at),
            report: LimitsReport::parse(json.as_bytes()).unwrap(),
        }
    }

    fn percents(reports: &[Received], now: u64) -> Vec<(String, String)> {
        newest(reports.iter(), time(now))
            .into_iter()
            .flat_map(|(account, limits)| {
                limits
                    .into_iter()
                    .map(move |limit| (account.to_string(), limit.percent.to_string()))
            })
            .collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(account, percent)| ((*account).to_owned(), (*percent).to_owned()))
            .collect()
    }

    #[test]
    fn the_newest_report_of_each_account_wins() {
        let newer = received(NOW, NOW - 10, &[("a", 1), ("b", 2)]);
        let older = received(NOW, NOW - 20, &[("b", 3), ("c", 4)]);
        let expected = pairs(&[("a", "1"), ("b", "2"), ("c", "4")]);
        let mut reports = [newer, older];

        assert_eq!(percents(&reports, NOW), expected);
        reports.reverse();
        assert_eq!(percents(&reports, NOW), expected);
    }

    #[test]
    fn a_report_is_dropped_after_twenty_minutes() {
        let reports = [received(NOW, NOW, &[("a", 1)])];

        assert_eq!(percents(&reports, NOW + 1200), pairs(&[("a", "1")]));
        assert_eq!(percents(&reports, NOW + 1201), []);
    }

    #[test]
    fn a_fetch_time_in_the_future_counts_as_the_time_of_receipt() {
        let ahead = received(NOW, NOW + 9000, &[("a", 1)]);
        let later = received(NOW + 60, NOW + 30, &[("a", 2)]);

        assert_eq!(percents(std::slice::from_ref(&ahead), NOW + 1201), []);
        assert_eq!(percents(&[ahead, later], NOW + 60), pairs(&[("a", "2")]));
    }

    #[test]
    fn a_server_clock_set_back_drops_nothing() {
        let reports = [received(NOW, NOW, &[("a", 1)])];

        assert_eq!(percents(&reports, NOW - 5000), pairs(&[("a", "1")]));
    }
}
