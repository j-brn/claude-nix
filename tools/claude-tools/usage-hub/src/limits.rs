//! The latest limits report of every machine.

use std::collections::BTreeMap;

use usage_format::{Account, Int53, Limit, LimitsReport, MAX_REPORT_AGE};

use crate::machine_files::{MachineFiles, Received};

impl MachineFiles<LimitsReport> {
    /// The limits of each account at `now`.
    pub fn current(&self, now: Int53) -> BTreeMap<Account, Vec<Limit>> {
        newest(self.lock().values(), now)
    }
}

fn newest<'a>(
    reports: impl Iterator<Item = &'a Received<LimitsReport>>,
    now: Int53,
) -> BTreeMap<Account, Vec<Limit>> {
    let mut fresh: Vec<_> = reports
        .map(|received| {
            // A clock that runs ahead must not keep a report fresh after its machine is gone.
            let fetched_at = received.content.fetched_at().min(received.at).min(now);

            (fetched_at, &received.content)
        })
        .filter(|(fetched_at, _)| u64::from(now) - u64::from(*fetched_at) <= MAX_REPORT_AGE)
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

    fn received(at: u64, fetched_at: u64, accounts: &[(&str, u16)]) -> Received<LimitsReport> {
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
            content: LimitsReport::parse(json.as_bytes()).unwrap(),
        }
    }

    fn percents(reports: &[Received<LimitsReport>], now: u64) -> Vec<(String, String)> {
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
