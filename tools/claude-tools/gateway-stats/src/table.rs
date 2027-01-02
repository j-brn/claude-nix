//! The totals as text: a table for each way to group them, and how fresh they are.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::iter;

use anyhow::Result;
use clap::ValueEnum;
use jiff::ToSpan;
use jiff::civil::Date;
use usage_format::{DayFile, DayName, Int53, Row, utc_date, utc_time};

use crate::sync_record::{SyncRecord, SyncState};
use crate::task_names;
use crate::usage_dir::{DOWNLOADED, DayDir, UsageDir};

const COLUMNS: [&str; 7] = [
    "in",
    "out",
    "cache-read",
    "cache-write",
    "unclassified",
    "calls",
    "est. $",
];
const MICRO_PER_CENT: u128 = 10_000;
const MAX_LINES: usize = 25;
const MAX_REFUSED_DAYS: usize = 5;
const ALL_GROUPS: [Group; 3] = [Group::Account, Group::Model, Group::Project];

/// Which UTC days are summed.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Window {
    Today,
    #[value(name = "7d")]
    Week,
    #[value(name = "30d")]
    Month,
    All,
}

/// What a line of a table stands for.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Group {
    Account,
    Model,
    Project,
}

impl Window {
    fn days(self) -> Option<i64> {
        match self {
            Self::Today => Some(1),
            Self::Week => Some(7),
            Self::Month => Some(30),
            Self::All => None,
        }
    }

    fn covers(self, day: DayName, today: Date) -> bool {
        self.days()
            .is_none_or(|days| (0..days).contains(&day.age(today)))
    }

    fn title(self, today: Date) -> String {
        match self.days() {
            None => "all days".to_owned(),
            Some(1) => format!("{today}"),
            Some(days) => {
                let first = today.saturating_sub((days - 1).days());

                format!("{first} to {today}")
            }
        }
    }
}

impl Group {
    fn heading(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Model => "model",
            Self::Project => "project",
        }
    }

    fn name(self, row: &Row) -> &str {
        match self {
            Self::Account => row.account.as_str(),
            Self::Model => row.model.as_str(),
            Self::Project => row.project.as_str(),
        }
    }
}

// The sums are wider than the counts, which can reach 2^53 in each row.
#[derive(Default)]
struct Totals {
    counts: [u128; 6],
    usd_micro: u128,
    has_priced: bool,
    has_unpriced: bool,
}

impl Totals {
    fn of(row: &Row) -> Self {
        let counts = [
            row.input,
            row.output,
            row.cache_read,
            row.cache_write,
            row.unclassified,
            row.calls,
        ];

        Self {
            counts: counts.map(|count| u64::from(count).into()),
            usd_micro: row.usd_micro.map_or(0, |cost| u64::from(cost).into()),
            has_priced: row.usd_micro.is_some(),
            has_unpriced: row.usd_micro.is_none(),
        }
    }

    fn add(&mut self, other: &Self) {
        for (sum, count) in self.counts.iter_mut().zip(other.counts) {
            *sum += count;
        }

        self.usd_micro += other.usd_micro;
        self.has_priced |= other.has_priced;
        self.has_unpriced |= other.has_unpriced;
    }

    fn sum<'a>(parts: impl IntoIterator<Item = &'a (String, Self)>) -> Self {
        let mut sum = Self::default();

        for (_, part) in parts {
            sum.add(part);
        }

        sum
    }

    fn tokens(&self) -> u128 {
        let [tokens @ .., _calls] = &self.counts;

        tokens.iter().sum()
    }

    fn cost(&self) -> String {
        if self.has_unpriced && !self.has_priced {
            return "?".to_owned();
        }

        let cents = (self.usd_micro + MICRO_PER_CENT / 2) / MICRO_PER_CENT;
        let bound = if self.has_unpriced { ">=" } else { "" };

        format!("{bound}{}.{:02}", grouped(cents / 100), cents % 100)
    }

    fn cells(&self, name: &str) -> Vec<String> {
        let mut cells = vec![name.to_owned()];

        cells.extend(self.counts.map(grouped));
        cells.push(self.cost());

        cells
    }
}

/// The table of the days in `window` at the time `now` with every name of the group `by`, or a
/// table with the largest names of each group and of this machine's tasks, and how fresh their
/// content is.
///
/// # Errors
///
/// When the statistics cannot be read. A single broken day is only named on stderr.
pub fn text(usage: &UsageDir, window: Window, by: Option<Group>, now: Int53) -> Result<String> {
    let today = utc_date(now);
    let groups = by.map_or(ALL_GROUPS.to_vec(), |group| vec![group]);
    let mut sums: Vec<BTreeMap<String, Totals>> = groups.iter().map(|_| BTreeMap::new()).collect();
    let mut has_days = false;
    let peers = usage.peers()?;
    let dirs = iter::once(usage.local()).chain(peers.iter().map(|peer| usage.peer(peer)));

    for dir in dirs {
        for day in dir.days()? {
            has_days = true;

            if !window.covers(day, today) {
                continue;
            }

            let Some(file) = read_day(&dir, day) else {
                continue;
            };

            for row in file.rows() {
                let totals = Totals::of(row);

                for (group, sums) in groups.iter().zip(&mut sums) {
                    let name = group.name(row).to_owned();

                    sums.entry(name).or_default().add(&totals);
                }
            }
        }
    }

    if !has_days {
        return Ok(
            "No usage is recorded. Statistics are off unless claude.gateway.stats.enable is set.\n"
                .to_owned(),
        );
    }

    let mut text = format!("Usage of all machines, {} (UTC)\n\n", window.title(today));
    let max = if by.is_some() { usize::MAX } else { MAX_LINES };

    for (group, sums) in groups.iter().zip(sums) {
        text.push_str(&table(group.heading(), sums, max));
        text.push('\n');
    }

    if by.is_none() {
        let sums = task_sums(usage, window, today)?;

        if !sums.is_empty() {
            text.push_str(&table("Tasks of this machine", sums, max));
            text.push('\n');
        }
    }

    text.push_str(
        "Cache writes of Claude models are priced at the 1-hour price, so their estimate is an upper \
         bound.\n",
    );
    text.push_str("?: no known price. >=: a part has no known price and is not included.\n\n");
    text.push_str(&freshness(usage)?);

    Ok(text)
}

fn task_sums(usage: &UsageDir, window: Window, today: Date) -> Result<BTreeMap<String, Totals>> {
    let dir = usage.tasks();
    let mut sums: BTreeMap<String, Totals> = BTreeMap::new();
    let names = task_names::read(usage)
        .inspect_err(|e| eprintln!("claude-gateway-stats: task-names.json: {e:#}"))
        .unwrap_or_default();

    for day in dir.days()? {
        if !window.covers(day, today) {
            continue;
        }

        for row in read_day(&dir, day).iter().flat_map(DayFile::rows) {
            let id = row.project.as_str();
            let task = match names.name(id) {
                Some(name) => format!("{name} ({id})"),
                None => id.to_owned(),
            };

            sums.entry(task).or_default().add(&Totals::of(row));
        }
    }

    Ok(sums)
}

fn read_day(dir: &DayDir, day: DayName) -> Option<DayFile> {
    let path = dir.path(day);
    let file = fs::read(&path)
        .map_err(anyhow::Error::from)
        .and_then(|json| Ok(DayFile::parse(&json)?));

    file.inspect_err(|e| eprintln!("claude-gateway-stats: left out {}: {e:#}", path.display()))
        .ok()
}

/// The `max` names with the most tokens, one line for all others, and the total.
fn table(heading: &str, sums: BTreeMap<String, Totals>, max: usize) -> String {
    let mut sums: Vec<(String, Totals)> = sums.into_iter().collect();

    sums.sort_by_key(|(_, totals)| Reverse(totals.tokens()));

    let (shown, rest) = sums.split_at(max.min(sums.len()));
    let mut lines = vec![vec![heading.to_owned()]];

    lines[0].extend(COLUMNS.map(str::to_owned));
    lines.extend(shown.iter().map(|(name, totals)| totals.cells(name)));

    if !rest.is_empty() {
        lines.push(Totals::sum(rest).cells(&format!("({} more)", rest.len())));
    }

    lines.push(Totals::sum(&sums).cells("total"));

    aligned(&lines)
}

/// The cells in columns, of which only the first is aligned to the left.
fn aligned(lines: &[Vec<String>]) -> String {
    let width = |column: usize| lines.iter().map(|line| line[column].len()).max();
    let widths: Vec<usize> = (0..=COLUMNS.len()).filter_map(width).collect();
    let mut text = String::new();

    for line in lines {
        text.push_str(&format!("{:<1$}", line[0], widths[0]));

        for (cell, width) in line.iter().zip(&widths).skip(1) {
            text.push_str(&format!("  {cell:>width$}"));
        }

        text.push('\n');
    }

    text
}

/// The number with a comma after every three digits from the right.
fn grouped(number: u128) -> String {
    let digits = number.to_string();
    let mut text = String::new();

    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }

        text.push(digit);
    }

    text
}

fn freshness(usage: &UsageDir) -> Result<String> {
    let record = SyncRecord::read(&usage.sync()).unwrap_or_else(|e| {
        eprintln!("claude-gateway-stats: sync.json: {e:#}");

        None
    });
    let mut text = String::new();
    let mut counted = None;

    for day in usage.raw().days()? {
        let modified = usage.local().modified(day)?;

        counted = counted.max(modified.filter(|time| *time != DOWNLOADED));
    }

    match counted {
        Some(time) => writeln!(text, "This machine: calls until {}", minute(time.into()))?,
        None => writeln!(text, "This machine: no recent calls")?,
    }

    for peer in usage.peers()? {
        let last_push = record.as_ref().and_then(|r| r.last_push.get(&peer));
        let last_push = last_push.map_or_else(|| "unknown".to_owned(), |time| minute(*time));

        writeln!(text, "{peer}: last push {last_push}")?;
    }

    text.push_str(&service(record.as_ref()));

    Ok(text)
}

fn service(record: Option<&SyncRecord>) -> String {
    let Some(record) = record else {
        return "Service: never synced\n".to_owned();
    };
    let succeeded = record
        .succeeded_at
        .map_or_else(|| "never".to_owned(), minute);
    let mut text = format!("Service: last synced {succeeded}");

    if record.state == SyncState::Ok && record.succeeded_at != Some(record.attempted_at) {
        text.push_str(&format!(
            "; incomplete {}: a local file could not be read or written",
            minute(record.attempted_at)
        ));
    }

    if record.state != SyncState::Ok {
        text.push_str(&format!(
            "; failed {}: {}",
            minute(record.attempted_at),
            record.state
        ));
    }

    if !record.refused_days.is_empty() {
        let newest = record.refused_days.iter().rev().take(MAX_REFUSED_DAYS);
        let days: Vec<String> = newest.map(DayName::to_string).collect();

        text.push_str(&format!("; refused days: {}", days.join(", ")));

        if record.refused_days.len() > days.len() {
            let more = record.refused_days.len() - days.len();

            text.push_str(&format!(" and {more} more"));
        }
    }

    text.push('\n');
    text
}

fn minute(time: Int53) -> String {
    utc_time(time).strftime("%Y-%m-%d %H:%M UTC").to_string()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn a_window_is_the_last_days_up_to_today() {
        let today = date(2027, 3, 1);
        let covered = |window: Window, day: &str| window.covers(day.parse().unwrap(), today);

        assert!(covered(Window::Today, "2027-03-01"));
        assert!(!covered(Window::Today, "2027-02-28"));
        assert!(covered(Window::Month, "2027-01-31"));
        assert!(!covered(Window::Month, "2027-01-30"));
        assert!(!covered(Window::Month, "2027-03-02"));
        assert!(covered(Window::All, "2027-03-02"));
        assert_eq!(Window::Week.title(today), "2027-02-23 to 2027-03-01");
    }

    #[test]
    fn numbers_are_grouped_by_thousands() {
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(grouped(number), text);
        }
    }
}
