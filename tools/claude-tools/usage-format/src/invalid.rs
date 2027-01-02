use serde::Serialize;

use crate::day_file::{MAX_ACCOUNTS_PER_DAY, MAX_MODELS_PER_DAY, MAX_PROJECTS_PER_DAY, MAX_ROWS};
use crate::day_name::FIRST_DAY;
use crate::int53::Int53;
use crate::limits::{MAX_LIMITS_PER_ACCOUNT, MAX_REPORT_ACCOUNTS, Percent};
use crate::names::{
    MAX_ACCOUNT_LEN, MAX_LIMIT_NAME_LEN, MAX_MACHINE_LEN, MAX_MODEL_LEN, MAX_PROJECT_LEN,
    MAX_TASK_NAME_LEN,
};
use crate::task_names::MAX_TASK_NAMES;

/// Why content was refused. No message repeats any of the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Invalid {
    /// The JSON is broken, or has another shape, name or number than expected.
    #[error("invalid content at line {line} column {column}")]
    Json {
        /// The line of the first fault, from 1.
        line: usize,
        /// The column of the first fault, from 1.
        column: usize,
    },
    /// The JSON has valid content that is not spelled as this crate writes it.
    #[error("the JSON is not in its canonical form")]
    NotCanonical,
    /// A number is over [`Int53::MAX`].
    #[error("a number is over {}", Int53::MAX)]
    Number,
    /// A percentage is over [`Percent::MAX`].
    #[error("a percentage is over {}", Percent::MAX)]
    Percent,
    /// The text is no [`Account`](crate::Account).
    #[error(
        r#"an account is not 1 to {MAX_ACCOUNT_LEN} printable ASCII characters without " and \"#
    )]
    Account,
    /// The text is no [`Model`](crate::Model).
    #[error("a model is not 1 to {MAX_MODEL_LEN} characters of A-Z, a-z, 0-9 and ._:/-")]
    Model,
    /// The text is no [`Project`](crate::Project).
    #[error("a project is not 1 to {MAX_PROJECT_LEN} characters of A-Z, a-z, 0-9, _ and -")]
    Project,
    /// The text is no [`LimitName`](crate::LimitName).
    #[error(
        "a limit name is not 1 to {MAX_LIMIT_NAME_LEN} characters of A-Z, a-z, 0-9, space and ._()-"
    )]
    LimitName,
    /// The text is no [`Machine`](crate::Machine).
    #[error("a machine is not 1 to {MAX_MACHINE_LEN} characters of a-z, 0-9 and -, or is `limits`")]
    Machine,
    /// The text is no [`TaskName`](crate::TaskName).
    #[error(
        "a task name is not 1 to {MAX_TASK_NAME_LEN} characters of a-z, 0-9 and -, or starts with -"
    )]
    TaskName,
    /// The text is no [`Sha256Hex`](crate::Sha256Hex).
    #[error("a hash is not 64 characters of 0-9 and a-f")]
    Hash,
    /// The text is no date in the spelling of a [`DayName`](crate::DayName).
    #[error("a day is not a date like 2026-12-31")]
    DayName,
    /// The day is before [`FIRST_DAY`].
    #[error("the day is before {FIRST_DAY}")]
    DayTooEarly,
    /// The day is more than one day ahead.
    #[error("the day is after tomorrow")]
    DayTooLate,
    /// A day has more than [`MAX_ROWS`].
    #[error("more than {MAX_ROWS} rows")]
    TooManyRows,
    /// The rows of a day are not in their one order, or two have the same names.
    #[error("the rows do not ascend by account, model and project")]
    RowOrder,
    /// A day has more than [`MAX_ACCOUNTS_PER_DAY`].
    #[error("more than {MAX_ACCOUNTS_PER_DAY} accounts in a day")]
    TooManyAccounts,
    /// A day has more than [`MAX_MODELS_PER_DAY`].
    #[error("more than {MAX_MODELS_PER_DAY} models in a day")]
    TooManyModels,
    /// A day has more than [`MAX_PROJECTS_PER_DAY`].
    #[error("more than {MAX_PROJECTS_PER_DAY} projects in a day")]
    TooManyProjects,
    /// A report has more than [`MAX_REPORT_ACCOUNTS`].
    #[error("more than {MAX_REPORT_ACCOUNTS} accounts in a limits report")]
    TooManyReportAccounts,
    /// An account of a report has more than [`MAX_LIMITS_PER_ACCOUNT`].
    #[error("more than {MAX_LIMITS_PER_ACCOUNT} limits of an account")]
    TooManyLimits,
    /// More than [`MAX_TASK_NAMES`] tasks are named.
    #[error("more than {MAX_TASK_NAMES} task names")]
    TooManyTaskNames,
    /// A report names a limit of an account twice.
    #[error("an account has a limit twice")]
    LimitTwice,
}

/// Returns `parsed` when `json` is exactly what it is written as, so that equal content has equal
/// bytes and with them an equal hash.
pub(crate) fn canonical<T: Serialize>(parsed: T, json: &[u8]) -> Result<T, Invalid> {
    let same = serde_json::to_vec(&parsed)? == json;

    same.then_some(parsed).ok_or(Invalid::NotCanonical)
}

impl From<serde_json::Error> for Invalid {
    fn from(error: serde_json::Error) -> Self {
        Self::Json {
            line: error.line(),
            column: error.column(),
        }
    }
}
