use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::int53::Int53;
use crate::invalid::{Invalid, canonical};
use crate::names::{Account, Model, Project};

/// The most rows of a day.
pub const MAX_ROWS: usize = 2000;
/// The most accounts of a day.
pub const MAX_ACCOUNTS_PER_DAY: usize = 20;
/// The most models of a day, `(other)` included.
pub const MAX_MODELS_PER_DAY: usize = 30;
/// The most projects of a day, `(other)` included.
pub const MAX_PROJECTS_PER_DAY: usize = 200;

// What is left of MAX_ROWS holds one row for each pair of an account and a model.
const KEPT_ROWS: usize = MAX_ROWS - MAX_ACCOUNTS_PER_DAY * MAX_MODELS_PER_DAY;

/// A day's totals of one account, model and project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    /// The label of the account.
    pub account: Account,
    /// The model that answered.
    pub model: Model,
    /// The project of the session.
    pub project: Project,
    /// Input tokens.
    #[serde(rename = "in")]
    pub input: Int53,
    /// Output tokens.
    #[serde(rename = "out")]
    pub output: Int53,
    /// Tokens read from the cache.
    #[serde(rename = "cr")]
    pub cache_read: Int53,
    /// Tokens written to the cache.
    #[serde(rename = "cw")]
    pub cache_write: Int53,
    /// Tokens of no known kind.
    #[serde(rename = "un")]
    pub unclassified: Int53,
    /// Calls of the model.
    pub calls: Int53,
    /// The estimated cost in millionths of a dollar, `None` without a known price.
    // Without the attribute a missing key would read as null.
    #[serde(deserialize_with = "Option::deserialize")]
    pub usd_micro: Option<Int53>,
}

impl Row {
    fn key(&self) -> (&Account, &Model, &Project) {
        (&self.account, &self.model, &self.project)
    }

    /// Adds the counts of `other`. The cost is known only when both are.
    pub fn add(&mut self, other: &Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.unclassified = self.unclassified.saturating_add(other.unclassified);
        self.calls = self.calls.saturating_add(other.calls);
        self.usd_micro = self
            .usd_micro
            .zip(other.usd_micro)
            .map(|(cost, more)| cost.saturating_add(more));
    }

    /// The tokens of every kind.
    pub fn tokens(&self) -> u128 {
        [
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            self.unclassified,
        ]
        .into_iter()
        .map(|tokens| u128::from(u64::from(tokens)))
        .sum()
    }
}

/// The totals of one machine and day, within the limits of a day and in the one order that
/// gives equal content equal bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DayFile {
    rows: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unchecked {
    rows: Vec<Row>,
}

impl DayFile {
    /// Takes the rows of a day.
    ///
    /// # Errors
    ///
    /// When `rows` do not strictly ascend by account, model and project, or exceed a limit.
    pub fn new(rows: Vec<Row>) -> Result<Self, Invalid> {
        if rows.len() > MAX_ROWS {
            return Err(Invalid::TooManyRows);
        }

        if !rows.is_sorted_by(|a, b| a.key() < b.key()) {
            return Err(Invalid::RowOrder);
        }

        if distinct(&rows, |row| &row.account) > MAX_ACCOUNTS_PER_DAY {
            return Err(Invalid::TooManyAccounts);
        }

        if distinct(&rows, |row| &row.model) > MAX_MODELS_PER_DAY {
            return Err(Invalid::TooManyModels);
        }

        if distinct(&rows, |row| &row.project) > MAX_PROJECTS_PER_DAY {
            return Err(Invalid::TooManyProjects);
        }

        Ok(Self { rows })
    }

    /// Sums `rows`, which come in any order and number, into a day. Beyond a limit of the day the
    /// smallest accounts, models, projects or rows become `(other)`. Equal rows give an equal day.
    pub fn fit(rows: impl IntoIterator<Item = Row>) -> Self {
        let (account, model, project) = (Account::other(), Model::other(), Project::other());
        let rows = merged(rows);
        let rows = fold(rows, MAX_ACCOUNTS_PER_DAY, &account, |row| &mut row.account);
        let rows = fold(rows, MAX_MODELS_PER_DAY, &model, |row| &mut row.model);
        let mut rows = fold(rows, MAX_PROJECTS_PER_DAY, &project, |row| &mut row.project);

        if rows.len() > MAX_ROWS {
            rows.sort_by_cached_key(|row| Reverse(row.tokens()));

            for row in &mut rows[KEPT_ROWS..] {
                row.project = project.clone();
            }

            // The rows can have brought `(other)` in as one project too many.
            rows = fold(merged(rows), MAX_PROJECTS_PER_DAY, &project, |row| {
                &mut row.project
            });
        }

        Self { rows }
    }

    /// Reads a day from its JSON.
    ///
    /// # Errors
    ///
    /// When `json` has another shape, its rows are refused by [`DayFile::new`], or it is not in
    /// the form that serializing the day gives.
    pub fn parse(json: &[u8]) -> Result<Self, Invalid> {
        let day: Unchecked = serde_json::from_slice(json)?;

        canonical(Self::new(day.rows)?, json)
    }

    /// The rows in their order.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
}

fn distinct<T: Ord>(rows: &[Row], name: impl Fn(&Row) -> &T) -> usize {
    let names: BTreeSet<&T> = rows.iter().map(name).collect();

    names.len()
}

/// One row for each account, model and project, in the order of a day.
fn merged(rows: impl IntoIterator<Item = Row>) -> Vec<Row> {
    let mut sums: BTreeMap<(Account, Model, Project), Row> = BTreeMap::new();

    for row in rows {
        let key = (row.account.clone(), row.model.clone(), row.project.clone());

        sums.entry(key)
            .and_modify(|sum| sum.add(&row))
            .or_insert(row);
    }

    sums.into_values().collect()
}

/// Leaves at most `max` different names, by turning all but those with the most tokens into
/// `other`.
fn fold<T: Ord + Clone>(
    mut rows: Vec<Row>,
    max: usize,
    other: &T,
    name: fn(&mut Row) -> &mut T,
) -> Vec<Row> {
    let mut sizes: BTreeMap<T, u128> = BTreeMap::new();

    for row in &mut rows {
        let tokens = row.tokens();

        *sizes.entry(name(row).clone()).or_default() += tokens;
    }

    if sizes.len() <= max {
        return rows;
    }

    sizes.remove(other);

    let mut largest: Vec<(T, u128)> = sizes.into_iter().collect();

    // Stable, so names with equally many tokens stay in their order.
    largest.sort_by_key(|(_, tokens)| Reverse(*tokens));

    let kept: BTreeSet<T> = largest.drain(..max - 1).map(|(name, _)| name).collect();

    for row in &mut rows {
        let name = name(row);

        if !kept.contains(name) {
            *name = other.clone();
        }
    }

    merged(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_BODY;

    fn row(account: usize, model: usize, project: usize) -> Row {
        let one = Int53::try_from(1).unwrap();

        Row {
            account: Account::new(format!("a{account:0>99}")).unwrap(),
            model: Model::new(format!("m{model:0>79}")).unwrap(),
            project: Project::new(format!("p{project:0>59}")).unwrap(),
            input: one,
            output: one,
            cache_read: one,
            cache_write: one,
            unclassified: one,
            calls: one,
            usd_micro: None,
        }
    }

    #[test]
    fn a_day_has_one_shape() {
        let json = r#"{"rows":[{"account":"a","model":"m","project":"p","in":1,"out":2,"cr":3,"cw":4,"un":5,"calls":6,"usd_micro":null}]}"#;
        let day = DayFile::parse(json.as_bytes()).unwrap();

        assert_eq!(serde_json::to_string(&day).unwrap(), json);
        assert!(DayFile::parse(br#"{"rows":[]}"#).is_ok());

        let largest = json.replace("\"in\":1", "\"in\":9007199254740992");

        assert!(DayFile::parse(largest.as_bytes()).is_ok());

        for (from, to) in [
            ("\"in\":1", "\"in\":9007199254740993"),
            ("\"in\":1", "\"in\":-1"),
            ("\"in\":1", "\"in\":1.0"),
            ("\"in\":1", "\"in\":\"1\""),
            ("\"in\":1,", ""),
            ("\"in\":1", "\"in\":1,\"in\":1"),
            ("\"in\":1", "\"in\":1,\"x\":1"),
            (",\"usd_micro\":null", ""),
            ("\"model\":\"m\"", "\"model\":\"m m\""),
            ("]}", "],\"x\":1}"),
            ("]}", "]}{}"),
        ] {
            let bad = json.replacen(from, to, 1);

            assert_ne!(bad, json);
            assert!(
                matches!(DayFile::parse(bad.as_bytes()), Err(Invalid::Json { .. })),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_day_has_one_spelling() {
        let json = r#"{"rows":[{"account":"a","model":"m","project":"p","in":1,"out":2,"cr":3,"cw":4,"un":5,"calls":6,"usd_micro":null}]}"#;

        for (from, to) in [
            (json, "[[]]"),
            (json, r#"{"rows":[["a","m","p",1,2,3,4,5,6,null]]}"#),
            (":1,", ": 1,"),
            ("]}", "]}\n"),
            (r#""in":1,"out":2"#, r#""out":2,"in":1"#),
            (r#""a""#, r#""\u0061""#),
        ] {
            let bad = json.replacen(from, to, 1);

            assert_ne!(bad, json);
            assert_eq!(
                DayFile::parse(bad.as_bytes()),
                Err(Invalid::NotCanonical),
                "{bad}"
            );
        }
    }

    #[test]
    fn rows_strictly_ascend() {
        let sorted = vec![row(1, 2, 2), row(1, 2, 3), row(1, 3, 1), row(2, 1, 1)];

        assert!(DayFile::new(sorted.clone()).is_ok());

        for i in 1..sorted.len() {
            let mut swapped = sorted.clone();
            let mut doubled = sorted.clone();

            swapped.swap(i - 1, i);
            doubled[i] = doubled[i - 1].clone();
            assert_eq!(DayFile::new(swapped), Err(Invalid::RowOrder));
            assert_eq!(DayFile::new(doubled), Err(Invalid::RowOrder));
        }
    }

    #[test]
    fn each_limit_of_a_day_holds_at_its_bound() {
        let accounts = |n| DayFile::new((0..n).map(|i| row(i, 0, 0)).collect());
        let models = |n| DayFile::new((0..n).map(|i| row(0, i, 0)).collect());
        let projects = |n| DayFile::new((0..n).map(|i| row(0, 0, i)).collect());
        let rows = |n| DayFile::new((0..n).map(|i| row(0, i / 100, i % 100)).collect());

        assert!(accounts(20).is_ok());
        assert_eq!(accounts(21), Err(Invalid::TooManyAccounts));
        assert!(models(30).is_ok());
        assert_eq!(models(31), Err(Invalid::TooManyModels));
        assert!(projects(200).is_ok());
        assert_eq!(projects(201), Err(Invalid::TooManyProjects));
        assert!(rows(2000).is_ok());
        assert_eq!(rows(2001), Err(Invalid::TooManyRows));
    }

    #[test]
    fn the_largest_day_fits_in_a_body() {
        let rows = (0..MAX_ROWS)
            .map(|i| Row {
                input: Int53::MAX,
                output: Int53::MAX,
                cache_read: Int53::MAX,
                cache_write: Int53::MAX,
                unclassified: Int53::MAX,
                calls: Int53::MAX,
                usd_micro: Some(Int53::MAX),
                ..row(0, i / 100, i % 100)
            })
            .collect();
        let json = serde_json::to_vec(&DayFile::new(rows).unwrap()).unwrap();

        assert!(json.len() <= MAX_BODY, "{}", json.len());
    }

    /// `row` with `input` as its only tokens.
    fn sized(input: usize, row: Row) -> Row {
        let zero = Int53::default();

        Row {
            input: Int53::try_from(input as u64).unwrap(),
            output: zero,
            cache_read: zero,
            cache_write: zero,
            unclassified: zero,
            ..row
        }
    }

    fn fitted(mut rows: Vec<Row>) -> DayFile {
        let tokens: u128 = rows.iter().map(Row::tokens).sum();
        let calls: u64 = rows.iter().map(|row| u64::from(row.calls)).sum();
        let day = DayFile::fit(rows.clone());

        rows.reverse();
        assert_eq!(DayFile::fit(rows), day);
        assert_eq!(DayFile::new(day.rows.clone()).as_ref(), Ok(&day));
        assert_eq!(day.rows.iter().map(Row::tokens).sum::<u128>(), tokens);
        assert_eq!(
            day.rows.iter().map(|row| u64::from(row.calls)).sum::<u64>(),
            calls
        );

        day
    }

    #[test]
    fn fitting_sums_equal_names_and_keeps_an_unknown_cost() {
        let cost = |cost| Row {
            usd_micro: cost,
            ..row(1, 1, 1)
        };
        let one = Int53::try_from(1).ok();
        let two = Int53::try_from(2).ok();

        assert_eq!(fitted(vec![cost(one), cost(one)]).rows[0].usd_micro, two);
        assert_eq!(fitted(vec![cost(one), cost(None)]).rows[0].usd_micro, None);

        let most = Row {
            input: Int53::MAX,
            ..row(1, 1, 1)
        };

        assert_eq!(DayFile::fit([most.clone(), most]).rows[0].input, Int53::MAX);
        assert_eq!(DayFile::fit([]).rows, []);
    }

    #[test]
    fn fitting_folds_the_smallest_names_beyond_each_limit() {
        let accounts = fitted((0..21).map(|i| sized(i + 1, row(i, 0, 0))).collect());
        let models = fitted((0..31).map(|i| sized(i + 1, row(0, i, 0))).collect());
        let projects = fitted((0..201).map(|i| sized(i + 1, row(0, 0, i))).collect());

        assert_eq!(accounts.rows.len(), 20);
        assert_eq!(accounts.rows[0].account, Account::other());
        assert_eq!(accounts.rows[0].tokens(), 1 + 2);
        assert_eq!(models.rows.len(), 30);
        assert_eq!(models.rows[0].model, Model::other());
        assert_eq!(models.rows[0].tokens(), 1 + 2);
        assert_eq!(projects.rows.len(), 200);
        assert_eq!(projects.rows[0].project, Project::other());
        assert_eq!(projects.rows[0].tokens(), 1 + 2);

        let full = (0..20).map(|i| row(i, 0, 0)).collect();

        assert_eq!(fitted(full).rows.len(), 20);
    }

    #[test]
    fn fitting_keeps_the_largest_rows() {
        let rows = |n: usize| {
            fitted(
                (0..n)
                    .map(|i| sized(n - i, row(0, i / 200, i % 200)))
                    .collect(),
            )
        };

        assert_eq!(rows(2000).rows.len(), 2000);

        let day = rows(6000);
        let other = Project::other();
        let folded = day.rows.iter().filter(|row| row.project == other).count();

        assert!(day.rows.len() <= MAX_ROWS);
        assert!(folded <= 600);
        assert!(
            day.rows
                .iter()
                .any(|row| row.project != other && row.tokens() == 6000)
        );
    }
}
