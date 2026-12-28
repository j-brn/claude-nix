use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::int53::Int53;
use crate::invalid::Invalid;
use crate::names::{Account, Model, Project};

/// The most rows of a day.
pub const MAX_ROWS: usize = 2000;
/// The most accounts of a day.
pub const MAX_ACCOUNTS_PER_DAY: usize = 20;
/// The most models of a day, `(other)` included.
pub const MAX_MODELS_PER_DAY: usize = 30;
/// The most projects of a day, `(other)` included.
pub const MAX_PROJECTS_PER_DAY: usize = 200;

/// A day's totals of one account, model and project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub account: Account,
    pub model: Model,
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

    /// Reads a day from its JSON.
    ///
    /// # Errors
    ///
    /// When `json` has another shape or its rows are refused by [`DayFile::new`].
    pub fn parse(json: &[u8]) -> Result<Self, Invalid> {
        let day: Unchecked = serde_json::from_slice(json)?;

        Self::new(day.rows)
    }

    /// The rows in their order.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
}

fn distinct<T: Ord>(rows: &[Row], name: impl Fn(&Row) -> &T) -> usize {
    rows.iter().map(name).collect::<BTreeSet<_>>().len()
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
}
