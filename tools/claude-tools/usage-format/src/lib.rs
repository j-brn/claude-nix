//! The data that the usage service and the hosts exchange: a day of token totals, the limits
//! report, the index, the names in them, and their bounds.
//!
//! Every type can only be built from valid content, and parsing refuses unknown keys.

mod day_file;
mod day_name;
mod hash;
mod index;
mod int53;
mod invalid;
mod limits;
mod names;

pub use day_file::{
    DayFile, MAX_ACCOUNTS_PER_DAY, MAX_MODELS_PER_DAY, MAX_PROJECTS_PER_DAY, MAX_ROWS, Row,
};
pub use day_name::{DayName, FIRST_DAY, utc_date};
pub use hash::Sha256Hex;
pub use index::{Index, MachineIndex};
pub use int53::Int53;
pub use invalid::Invalid;
pub use limits::{
    AccountLimits, Limit, LimitsReport, MAX_LIMITS_PER_ACCOUNT, MAX_REPORT_ACCOUNTS, Percent,
};
pub use names::{
    AMBIGUOUS, Account, LimitName, MAX_ACCOUNT_LEN, MAX_LIMIT_NAME_LEN, MAX_MACHINE_LEN,
    MAX_MODEL_LEN, MAX_PROJECT_LEN, Machine, Model, OTHER, Project, UNKNOWN,
};

/// The most bytes a request or an answer of the service has as its body.
pub const MAX_BODY: usize = 1 << 20;
