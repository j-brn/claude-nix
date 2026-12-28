//! The accounts' current limits, as the gateway last fetched them.

use std::fs;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;
use usage_format::{
    AccountLimits, Int53, Invalid, Limit, LimitName, LimitsReport, MAX_REPORT_AGE, Percent,
};

use crate::accounts::Labels;
use crate::files::if_exists;

#[derive(Deserialize)]
struct Fetched {
    fetched_at: Int53,
    accounts: Vec<FetchedAccount>,
}

#[derive(Deserialize)]
struct FetchedAccount {
    stem: String,
    limits: Vec<FetchedLimit>,
}

#[derive(Deserialize)]
struct FetchedLimit {
    name: String,
    percent: f64,
    resets_at: Option<Int53>,
}

/// The report for the service from the file at `path`, `None` without the file or when its limits
/// are too old at `now`.
pub fn report(path: &Path, labels: &Labels, now: Int53) -> Result<Option<LimitsReport>> {
    let Some(json) = if_exists(fs::read(path))? else {
        return Ok(None);
    };
    let fetched: Fetched = serde_json::from_slice(&json).map_err(Invalid::from)?;
    let age = u64::from(now).saturating_sub(fetched.fetched_at.into());

    if age > MAX_REPORT_AGE {
        return Ok(None);
    }

    let accounts = fetched.accounts.into_iter().map(|account| AccountLimits {
        account: labels.of_stem(&account.stem),
        limits: account
            .limits
            .into_iter()
            .map(|limit| Limit {
                name: LimitName::fit(&limit.name),
                percent: Percent::fit(limit.percent),
                resets_at: limit.resets_at,
            })
            .collect(),
    });

    Ok(Some(LimitsReport::fit(fetched.fetched_at, accounts)))
}
