use crate::day_file::{MAX_ACCOUNTS_PER_DAY, MAX_MODELS_PER_DAY, MAX_PROJECTS_PER_DAY, MAX_ROWS};
use crate::day_name::FIRST_DAY;
use crate::int53::Int53;
use crate::limits::{MAX_LIMITS_PER_ACCOUNT, MAX_REPORT_ACCOUNTS, Percent};
use crate::names::{
    MAX_ACCOUNT_LEN, MAX_LIMIT_NAME_LEN, MAX_MACHINE_LEN, MAX_MODEL_LEN, MAX_PROJECT_LEN,
};

/// Why content was refused. No message repeats any of the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Invalid {
    #[error("not the expected JSON at line {line} column {column}")]
    Json { line: usize, column: usize },
    #[error("a number is over {}", Int53::MAX)]
    Number,
    #[error("a percentage is over {}", Percent::MAX)]
    Percent,
    #[error(
        r#"an account is not 1 to {MAX_ACCOUNT_LEN} printable ASCII characters without " and \"#
    )]
    Account,
    #[error("a model is not 1 to {MAX_MODEL_LEN} characters of A-Z, a-z, 0-9 and ._:/-")]
    Model,
    #[error("a project is not 1 to {MAX_PROJECT_LEN} characters of A-Z, a-z, 0-9, _ and -")]
    Project,
    #[error(
        "a limit name is not 1 to {MAX_LIMIT_NAME_LEN} characters of A-Z, a-z, 0-9, space and ._()-"
    )]
    LimitName,
    #[error("a machine is not 1 to {MAX_MACHINE_LEN} characters of a-z, 0-9 and -, or is `limits`")]
    Machine,
    #[error("a hash is not 64 characters of 0-9 and a-f")]
    Hash,
    #[error("a day is not a date like 2026-12-31")]
    DayName,
    #[error("the day is before {FIRST_DAY}")]
    DayTooEarly,
    #[error("the day is after tomorrow")]
    DayTooLate,
    #[error("more than {MAX_ROWS} rows")]
    TooManyRows,
    #[error("the rows do not ascend by account, model and project")]
    RowOrder,
    #[error("more than {MAX_ACCOUNTS_PER_DAY} accounts in a day")]
    TooManyAccounts,
    #[error("more than {MAX_MODELS_PER_DAY} models in a day")]
    TooManyModels,
    #[error("more than {MAX_PROJECTS_PER_DAY} projects in a day")]
    TooManyProjects,
    #[error("more than {MAX_REPORT_ACCOUNTS} accounts in a limits report")]
    TooManyReportAccounts,
    #[error("more than {MAX_LIMITS_PER_ACCOUNT} limits of an account")]
    TooManyLimits,
    #[error("an account has a limit twice")]
    LimitTwice,
}

impl From<serde_json::Error> for Invalid {
    fn from(error: serde_json::Error) -> Self {
        Self::Json {
            line: error.line(),
            column: error.column(),
        }
    }
}
