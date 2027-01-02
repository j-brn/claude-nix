//! The data that the usage service and the hosts exchange: a day of token totals, the limits
//! report, the indexes, the given names of tasks, the names in all of these, and their bounds.
//! Content from elsewhere is brought within the bounds by the `fit` functions. The hashes that let
//! machines in are parsed here too.
//!
//! Every type can only be built from valid content, and parsing refuses unknown keys. A day, a
//! limits report and the task names have one spelling only, the one that serializing gives.

mod day_file;
mod day_name;
mod hash;
mod index;
mod int53;
mod invalid;
mod limits;
mod names;
mod task_names;
mod token_hashes;

pub use day_file::{
    DayFile, MAX_ACCOUNTS_PER_DAY, MAX_MODELS_PER_DAY, MAX_PROJECTS_PER_DAY, MAX_ROWS, Row,
};
pub use day_name::{DayName, FIRST_DAY, utc_date, utc_time};
pub use hash::Sha256Hex;
pub use index::{Index, MachineIndex, TaskIndex};
pub use int53::Int53;
pub use invalid::Invalid;
pub use limits::{
    AccountLimits, Limit, LimitsReport, MAX_LIMITS_PER_ACCOUNT, MAX_REPORT_ACCOUNTS,
    MAX_REPORT_AGE, Percent,
};
pub use names::{
    AMBIGUOUS, Account, LimitName, MAX_ACCOUNT_LEN, MAX_LIMIT_NAME_LEN, MAX_MACHINE_LEN,
    MAX_MODEL_LEN, MAX_PROJECT_LEN, MAX_TASK_NAME_LEN, Machine, Model, OTHER, Project, TaskName,
    UNKNOWN,
};
pub use task_names::{MAX_TASK_NAMES, TaskNames};
pub use token_hashes::{TokenHashError, parse_token_hashes};

/// The most bytes a request or an answer of the service has as its body.
pub const MAX_BODY: usize = 1 << 20;
