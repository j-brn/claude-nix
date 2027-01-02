//! The totals of each day, summed from the gateway's records.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Result, anyhow};
use jiff::civil::Date;
use serde::Deserialize;
use usage_format::{Account, DayFile, DayName, Int53, Model, Project, Row};

use crate::accounts::Labels;
use crate::files;
use crate::prices::{PicoDollars, Prices, Tokens};
use crate::projects::Sessions;
use crate::usage_dir::UsageDir;

const RAW_KEPT_DAYS: i64 = 7;
const MAX_LINE: u64 = 64 << 10;

/// One line of the gateway's records, as far as it is used.
#[derive(Deserialize)]
struct Record {
    auth: String,
    model: String,
    sid: String,
    #[serde(flatten)]
    tokens: Tokens,
}

/// What names and prices the records.
struct Lookup<'a> {
    labels: Labels,
    is_complete: bool,
    sessions: Sessions,
    tasks: Sessions,
    prices: &'a Prices,
}

#[derive(Default)]
struct Sums(BTreeMap<(Account, Model, Project), (Row, Option<PicoDollars>)>);

/// Rolls up each day whose records changed since its last rollup, and removes the records of old
/// days. A day that fails is named on stderr and does not stop the others.
///
/// # Errors
///
/// When any day failed, or the days cannot be listed.
pub fn roll_up(
    usage: &UsageDir,
    projects: &Path,
    task_sessions: Option<&Path>,
    prices: &Prices,
    today: Date,
) -> Result<()> {
    let mut changed = Vec::new();

    for day in usage.raw().days()? {
        if !is_rolled_up(usage, day)? {
            changed.push(day);
        }
    }

    let mut failed = false;
    let mut empty = BTreeSet::new();

    if !changed.is_empty() {
        let lookup = Lookup::new(usage, projects, task_sessions, prices);

        for day in changed {
            match roll_up_day(usage, day, &lookup) {
                Ok(false) => {}
                Ok(true) => {
                    empty.insert(day);
                }
                Err(e) => {
                    eprintln!("claude-gateway-stats: rollup of {day}: {e:#}");
                    failed = true;
                }
            }
        }
    }

    for day in usage.raw().days()? {
        let done = empty.contains(&day) || is_rolled_up(usage, day)?;

        if done && day.age(today) > RAW_KEPT_DAYS {
            fs::remove_file(usage.raw().path(day))?;
        }
    }

    if failed {
        return Err(anyhow!("not every day was rolled up"));
    }

    Ok(())
}

/// Whether the totals of `day` and of its tasks are those of its records.
fn is_rolled_up(usage: &UsageDir, day: DayName) -> io::Result<bool> {
    let modified = usage.raw().modified(day)?;

    Ok(modified == usage.local().modified(day)? && modified == usage.tasks().modified(day)?)
}

/// Writes the totals of `day` and of its tasks, unless it has no records: the service may still
/// have the day from before. The result tells whether its file is empty, and not only without a
/// line that can be read.
fn roll_up_day(usage: &UsageDir, day: DayName, lookup: &Lookup) -> Result<bool> {
    // Taken before the read, so that a record written meanwhile makes the day differ again.
    let mut modified = usage.raw().modified(day)?;
    let mut records = BufReader::new(File::open(usage.raw().path(day))?);
    let mut sums = Sums::default();
    let mut task_sums = Sums::default();
    let mut broken: u64 = 0;

    loop {
        match next_line(&mut records)? {
            Line::Text(line) => {
                let record: Result<Record, _> = serde_json::from_slice(&line);

                if let Ok(record) = record {
                    let project = lookup.sessions.of_session(&record.sid).cloned();

                    sums.add(&record, project.unwrap_or_else(Project::unknown), lookup);

                    if let Some(task) = lookup.tasks.of_session(&record.sid) {
                        task_sums.add(&record, task.clone(), lookup);
                    }
                } else {
                    broken += 1;
                }
            }
            Line::TooLong => broken += 1,
            Line::End => break,
        }
    }

    if broken > 0 {
        eprintln!("claude-gateway-stats: broken lines skipped in the records of {day}: {broken}");
    }

    if sums.0.is_empty() {
        return Ok(broken == 0);
    }

    // Any other time makes the day differ again, until all names can be read.
    if !lookup.is_complete {
        modified = modified.map(|time| time + Duration::from_secs(1));
    }

    task_sums.write(&usage.tasks().path(day), modified)?;
    sums.write(&usage.local().path(day), modified)?;

    Ok(false)
}

impl<'a> Lookup<'a> {
    fn new(
        usage: &UsageDir,
        projects: &Path,
        task_sessions: Option<&Path>,
        prices: &'a Prices,
    ) -> Self {
        let labels = Labels::read(&usage.accounts())
            .inspect_err(|e| eprintln!("claude-gateway-stats: accounts.json: {e:#}"));

        let sessions = Sessions::of_projects(projects)
            .inspect_err(|e| eprintln!("claude-gateway-stats: listing the sessions: {e}"));

        let tasks = task_sessions
            .map_or_else(|| Ok(Sessions::default()), Sessions::of_tasks)
            .inspect_err(|e| eprintln!("claude-gateway-stats: listing the tasks' sessions: {e}"));

        Self {
            is_complete: labels.is_ok() && sessions.is_ok() && tasks.is_ok(),
            labels: labels.unwrap_or_default(),
            sessions: sessions.unwrap_or_default(),
            tasks: tasks.unwrap_or_default(),
            prices,
        }
    }
}

impl Sums {
    fn add(&mut self, record: &Record, project: Project, lookup: &Lookup) {
        let cost = lookup.prices.cost(&record.model, &record.tokens);
        let row = Row {
            account: lookup.labels.of_record(&record.auth),
            model: Model::fit(&record.model),
            project,
            input: record.tokens.input,
            output: record.tokens.output,
            cache_read: record.tokens.cache_read,
            cache_write: record.tokens.cache_write,
            unclassified: record.tokens.unclassified,
            calls: Int53::ONE,
            usd_micro: None,
        };
        let key = (row.account.clone(), row.model.clone(), row.project.clone());

        self.0
            .entry(key)
            .and_modify(|(sum, sum_cost)| {
                sum.add(&row);
                *sum_cost = sum_cost.zip(cost).map(|(sum, cost)| sum.plus(cost));
            })
            .or_insert((row, cost));
    }

    fn into_rows(self) -> impl Iterator<Item = Row> {
        self.0.into_values().map(|(row, cost)| Row {
            usd_micro: cost.map(PicoDollars::to_micro),
            ..row
        })
    }

    fn write(self, path: &Path, modified: Option<SystemTime>) -> Result<()> {
        let json = serde_json::to_vec(&DayFile::fit(self.into_rows()))?;

        DayFile::parse(&json)?;

        Ok(files::replace(path, &json, modified)?)
    }
}

enum Line {
    Text(Vec<u8>),
    TooLong,
    End,
}

/// The next line that is not empty.
fn next_line(records: &mut impl BufRead) -> io::Result<Line> {
    loop {
        let mut line = Vec::new();

        if records
            .by_ref()
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(Line::End);
        }

        if line.last() != Some(&b'\n') && line.len() as u64 == MAX_LINE {
            records.skip_until(b'\n')?;

            return Ok(Line::TooLong);
        }

        if line != b"\n" {
            return Ok(Line::Text(line));
        }
    }
}
