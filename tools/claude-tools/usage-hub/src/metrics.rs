//! The metrics as text, computed from the days, the limits and the times of the last pushes.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

use jiff::civil::Date;
use usage_format::{Account, DayFile, DayName, Int53, Limit, Machine, Model, OTHER, Project, Row};

const WINDOWS: [(&str, i64); 3] = [("today", 1), ("7d", 7), ("30d", 30)];
const HISTORY_DAYS: i64 = 30;
const MAX_ACCOUNTS: usize = 20;
const MAX_MODELS: usize = 15;
const MAX_PROJECTS: usize = 20;
const KINDS: [&str; 5] = [
    "input",
    "output",
    "cache_read",
    "cache_write",
    "unclassified",
];

// The sums are wider than the counts, which can reach 2^53 in each of thousands of rows.
#[derive(Default)]
struct Totals {
    tokens: [u128; KINDS.len()],
    calls: u128,
    usd_micro: Option<u128>,
}

impl Totals {
    fn of(row: &Row) -> Self {
        let tokens = [
            row.input,
            row.output,
            row.cache_read,
            row.cache_write,
            row.unclassified,
        ];

        Self {
            tokens: tokens.map(wide),
            calls: wide(row.calls),
            usd_micro: row.usd_micro.map(wide),
        }
    }

    fn add(&mut self, other: &Self) {
        for (sum, tokens) in self.tokens.iter_mut().zip(other.tokens) {
            *sum += tokens;
        }

        self.calls += other.calls;

        if let Some(usd_micro) = other.usd_micro {
            *self.usd_micro.get_or_insert_default() += usd_micro;
        }
    }

    fn all_tokens(&self) -> u128 {
        self.tokens.iter().sum()
    }
}

#[derive(Default)]
struct Window {
    models: BTreeMap<(Machine, Account, Model), Totals>,
    projects: BTreeMap<Project, Totals>,
    unpriced_tokens: u128,
}

impl Window {
    // Ranked per machine, so that one machine cannot push the accounts of another out.
    fn largest_accounts(&self) -> BTreeMap<&Machine, BTreeSet<&str>> {
        let machines: BTreeSet<&Machine> = self.models.keys().map(|(m, _, _)| m).collect();

        machines
            .into_iter()
            .map(|machine| {
                let accounts = self
                    .models
                    .iter()
                    .filter(|((m, _, _), _)| m == machine)
                    .map(|((_, account, _), totals)| (account.as_str(), totals));

                (machine, largest(accounts, MAX_ACCOUNTS))
            })
            .collect()
    }
}

/// The sums of the days that the metrics cover.
pub struct Usage {
    today: Date,
    windows: [Window; WINDOWS.len()],
    history: BTreeMap<(DayName, Machine), Totals>,
}

impl Usage {
    /// Starts without any day, where `today` is the current UTC day.
    pub fn new(today: Date) -> Self {
        Self {
            today,
            windows: Default::default(),
            history: BTreeMap::new(),
        }
    }

    /// Whether `day` is in any window or the history.
    pub fn covers(&self, day: DayName) -> bool {
        self.within(day, HISTORY_DAYS)
    }

    fn within(&self, day: DayName, days: i64) -> bool {
        let age = self.today.duration_since(day.date()).as_hours() / 24;

        (0..days).contains(&age)
    }

    /// Adds a covered day of `machine`.
    pub fn add(&mut self, machine: &Machine, day: DayName, file: &DayFile) {
        let covered = WINDOWS.map(|(_, days)| self.within(day, days));
        let history = self.history.entry((day, machine.clone())).or_default();

        for row in file.rows() {
            let totals = Totals::of(row);

            history.add(&totals);

            for (window, _) in self.windows.iter_mut().zip(covered).filter(|(_, c)| *c) {
                let model = (machine.clone(), row.account.clone(), row.model.clone());

                window.models.entry(model).or_default().add(&totals);
                window
                    .projects
                    .entry(row.project.clone())
                    .or_default()
                    .add(&totals);

                if totals.usd_micro.is_none() {
                    window.unpriced_tokens += totals.all_tokens();
                }
            }
        }
    }

    /// The text of all metrics, with the `limits` of each account and the time of each
    /// machine's `last_push`.
    pub fn text(
        &self,
        limits: &BTreeMap<Account, Vec<Limit>>,
        last_push: &BTreeMap<Machine, Int53>,
    ) -> String {
        let mut text = String::new();

        self.write_models(&mut text);
        self.write_projects(&mut text);
        gauge(
            &mut text,
            "claude_usage_day_tokens",
            "Tokens of a UTC day.",
            self.history.iter().flat_map(|((day, machine), totals)| {
                by_kind(format!(r#"day="{day}",machine="{machine}""#), totals)
            }),
        );
        write_limits(&mut text, limits);
        gauge(
            &mut text,
            "claude_usage_last_push_timestamp_seconds",
            "When the machine last stored anything.",
            last_push
                .iter()
                .map(|(machine, time)| (format!(r#"machine="{machine}""#), time)),
        );

        text
    }

    fn named_windows(&self) -> impl Iterator<Item = (&'static str, &Window)> {
        WINDOWS.iter().map(|(name, _)| *name).zip(&self.windows)
    }

    fn write_models(&self, text: &mut String) {
        let mut models = Vec::new();

        for (name, window) in self.named_windows() {
            let accounts = window.largest_accounts();
            let kept = largest(
                window.models.iter().map(|((_, _, m), t)| (m.as_str(), t)),
                MAX_MODELS,
            );
            let folded = sums(window.models.iter().map(|((machine, account, model), t)| {
                let account = kept_or_other(&accounts[machine], account.as_str());
                let model = kept_or_other(&kept, model.as_str());

                ((machine, account, model), t)
            }));

            for ((machine, account, model), totals) in folded {
                let labels = format!(
                    r#"window="{name}",machine="{machine}",account="{account}",model="{model}""#
                );

                models.push((labels, totals));
            }
        }

        gauge(
            text,
            "claude_usage_tokens",
            "Tokens of the window's UTC days.",
            models
                .iter()
                .flat_map(|(labels, totals)| by_kind(labels.clone(), totals)),
        );
        gauge(
            text,
            "claude_usage_calls",
            "Calls of the window's UTC days.",
            models.iter().map(|(labels, totals)| (labels, totals.calls)),
        );
        gauge(
            text,
            "claude_usage_cost_usd",
            "Estimated cost at API prices, without the calls that have no known price.",
            models.iter().filter_map(cost),
        );
        gauge(
            text,
            "claude_usage_unpriced_tokens",
            "Tokens without a known price.",
            self.named_windows()
                .map(|(name, window)| (format!(r#"window="{name}""#), window.unpriced_tokens)),
        );
    }

    fn write_projects(&self, text: &mut String) {
        let mut projects = Vec::new();

        for (name, window) in self.named_windows() {
            let all = || window.projects.iter().map(|(p, t)| (p.as_str(), t));
            let kept = largest(all(), MAX_PROJECTS);

            for (project, totals) in sums(all().map(|(p, t)| (kept_or_other(&kept, p), t))) {
                projects.push((format!(r#"window="{name}",project="{project}""#), totals));
            }
        }

        gauge(
            text,
            "claude_usage_project_tokens",
            "Tokens of a project in the window's UTC days.",
            projects
                .iter()
                .map(|(labels, totals)| (labels, totals.all_tokens())),
        );
        gauge(
            text,
            "claude_usage_project_cost_usd",
            "Estimated cost of a project, without the calls that have no known price.",
            projects.iter().filter_map(cost),
        );
    }
}

fn write_limits(text: &mut String, limits: &BTreeMap<Account, Vec<Limit>>) {
    let labelled = || {
        limits.iter().flat_map(|(account, limits)| {
            limits.iter().map(move |limit| {
                let labels = format!(r#"account="{account}",limit="{}""#, limit.name);

                (labels, limit)
            })
        })
    };

    gauge(
        text,
        "claude_limit_percent",
        "How much of the account's limit is used.",
        labelled().map(|(labels, limit)| (labels, limit.percent)),
    );
    gauge(
        text,
        "claude_limit_resets_at_seconds",
        "When the account's limit resets.",
        labelled().filter_map(|(labels, limit)| Some((labels, limit.resets_at?))),
    );
}

fn wide(count: Int53) -> u128 {
    u64::from(count).into()
}

fn sums<'a, K: Ord>(parts: impl Iterator<Item = (K, &'a Totals)>) -> BTreeMap<K, Totals> {
    let mut sums: BTreeMap<K, Totals> = BTreeMap::new();

    for (key, totals) in parts {
        sums.entry(key).or_default().add(totals);
    }

    sums
}

fn largest<'a>(
    parts: impl Iterator<Item = (&'a str, &'a Totals)>,
    count: usize,
) -> BTreeSet<&'a str> {
    let mut names: Vec<(&str, Totals)> = sums(parts.filter(|(name, _)| *name != OTHER))
        .into_iter()
        .collect();

    names.sort_by_key(|(_, totals)| Reverse(totals.all_tokens()));

    names
        .into_iter()
        .take(count)
        .map(|(name, _)| name)
        .collect()
}

fn kept_or_other<'a>(kept: &BTreeSet<&str>, name: &'a str) -> &'a str {
    if kept.contains(name) { name } else { OTHER }
}

fn by_kind(labels: String, totals: &Totals) -> impl Iterator<Item = (String, u128)> + use<> {
    KINDS
        .into_iter()
        .zip(totals.tokens)
        .map(move |(kind, tokens)| (format!(r#"{labels},kind="{kind}""#), tokens))
}

fn cost((labels, totals): &(String, Totals)) -> Option<(&String, String)> {
    let micro = totals.usd_micro?;

    Some((
        labels,
        format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000),
    ))
}

// No label value needs escaping: the types of the names allow no quote, backslash or newline.
fn gauge(
    text: &mut String,
    name: &str,
    help: &str,
    samples: impl Iterator<Item = (impl Display, impl Display)>,
) {
    text.push_str(&format!("# HELP {name} {help}\n# TYPE {name} gauge\n"));

    for (labels, value) in samples {
        text.push_str(&format!("{name}{{{labels}}} {value}\n"));
    }
}

#[cfg(test)]
mod tests;
