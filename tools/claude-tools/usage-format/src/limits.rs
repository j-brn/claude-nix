use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::int53::Int53;
use crate::invalid::{Invalid, canonical};
use crate::names::{Account, LimitName};

/// The most accounts of a limits report.
pub const MAX_REPORT_ACCOUNTS: usize = 20;
/// The most limits of an account in a limits report.
pub const MAX_LIMITS_PER_ACCOUNT: usize = 10;
/// The age in seconds from which a limits report no longer tells anything.
pub const MAX_REPORT_AGE: u64 = 20 * 60;

/// How much of a limit is used, a whole number of percent from 0 to 1000.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u16")]
pub struct Percent(u16);

impl Percent {
    /// The largest value.
    pub const MAX: Self = Self(1000);

    /// The percentage nearest to `value`.
    pub fn fit(value: f64) -> Self {
        Self(value.round().clamp(0.0, f64::from(Self::MAX.0)) as u16)
    }
}

impl TryFrom<u16> for Percent {
    type Error = Invalid;

    fn try_from(value: u16) -> Result<Self, Invalid> {
        (value <= Self::MAX.0)
            .then_some(Self(value))
            .ok_or(Invalid::Percent)
    }
}

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// One limit of an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    /// The name of the limit.
    pub name: LimitName,
    /// How much of it is used.
    pub percent: Percent,
    /// When the limit resets, in seconds since the epoch, `None` when that is unknown.
    // Without the attribute a missing key would read as null.
    #[serde(deserialize_with = "Option::deserialize")]
    pub resets_at: Option<Int53>,
}

/// The limits of one account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountLimits {
    /// The label of the account.
    pub account: Account,
    /// Its limits, each name once.
    pub limits: Vec<Limit>,
}

/// The limits of a machine's accounts at one time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LimitsReport {
    fetched_at: Int53,
    accounts: Vec<AccountLimits>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unchecked {
    fetched_at: Int53,
    accounts: Vec<AccountLimits>,
}

impl LimitsReport {
    /// Takes the limits fetched at `fetched_at`, in seconds since the epoch.
    ///
    /// # Errors
    ///
    /// When `accounts` exceed a limit or name a limit of an account twice.
    pub fn new(fetched_at: Int53, accounts: Vec<AccountLimits>) -> Result<Self, Invalid> {
        if accounts.len() > MAX_REPORT_ACCOUNTS {
            return Err(Invalid::TooManyReportAccounts);
        }

        let mut names: BTreeMap<&Account, BTreeSet<&LimitName>> = BTreeMap::new();

        for AccountLimits { account, limits } in &accounts {
            let of_account = names.entry(account).or_default();

            for limit in limits {
                if !of_account.insert(&limit.name) {
                    return Err(Invalid::LimitTwice);
                }
            }

            if of_account.len() > MAX_LIMITS_PER_ACCOUNT {
                return Err(Invalid::TooManyLimits);
            }
        }

        Ok(Self {
            fetched_at,
            accounts,
        })
    }

    /// Takes the limits fetched at `fetched_at`, in seconds since the epoch, and leaves out what
    /// [`LimitsReport::new`] would refuse: all but the first of each name, and whatever comes
    /// after a bound is reached.
    pub fn fit(fetched_at: Int53, accounts: impl IntoIterator<Item = AccountLimits>) -> Self {
        let mut fitted: Vec<AccountLimits> = Vec::new();

        for AccountLimits { account, limits } in accounts {
            let known = fitted.iter().position(|known| known.account == account);
            let index = match known {
                Some(index) => index,
                None if fitted.len() == MAX_REPORT_ACCOUNTS => continue,
                None => {
                    fitted.push(AccountLimits {
                        account,
                        limits: Vec::new(),
                    });

                    fitted.len() - 1
                }
            };
            let kept = &mut fitted[index].limits;

            for limit in limits {
                if kept.len() < MAX_LIMITS_PER_ACCOUNT
                    && !kept.iter().any(|known| known.name == limit.name)
                {
                    kept.push(limit);
                }
            }
        }

        Self {
            fetched_at,
            accounts: fitted,
        }
    }

    /// Reads a report from its JSON.
    ///
    /// # Errors
    ///
    /// When `json` has another shape, its accounts are refused by [`LimitsReport::new`], or it is
    /// not in the form that serializing the report gives.
    pub fn parse(json: &[u8]) -> Result<Self, Invalid> {
        let report: Unchecked = serde_json::from_slice(json)?;

        canonical(Self::new(report.fetched_at, report.accounts)?, json)
    }

    /// When the limits were fetched, in seconds since the epoch.
    pub fn fetched_at(&self) -> Int53 {
        self.fetched_at
    }

    /// The accounts in the order of the report.
    pub fn accounts(&self) -> &[AccountLimits] {
        &self.accounts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(name: usize, limits: std::ops::Range<usize>) -> AccountLimits {
        AccountLimits {
            account: Account::new(format!("a{name}")).unwrap(),
            limits: limits
                .map(|i| Limit {
                    name: LimitName::new(format!("l{i}")).unwrap(),
                    percent: Percent::MAX,
                    resets_at: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_report_has_one_shape() {
        let json = r#"{"fetched_at":1,"accounts":[{"account":"a","limits":[{"name":"l","percent":1000,"resets_at":null}]}]}"#;
        let report = LimitsReport::parse(json.as_bytes()).unwrap();

        assert_eq!(serde_json::to_string(&report).unwrap(), json);

        for (from, to) in [
            ("1000", "1001"),
            ("1000", "-1"),
            ("1000", "1.5"),
            (",\"resets_at\":null", ""),
            ("\"resets_at\":null", "\"resets_at\":null,\"x\":1"),
            ("\"account\"", "\"stem\""),
            ("\"fetched_at\":1", "\"fetched_at\":1,\"x\":1"),
            ("\"fetched_at\":1", "\"fetched_at\":null"),
        ] {
            let bad = json.replacen(from, to, 1);

            assert_ne!(bad, json);
            assert!(
                matches!(
                    LimitsReport::parse(bad.as_bytes()),
                    Err(Invalid::Json { .. })
                ),
                "{bad}"
            );
        }

        for (from, to) in [
            (
                json,
                r#"{"fetched_at":1,"accounts":[["a",[["l",1000,null]]]]}"#,
            ),
            (json, r#"{"accounts":[],"fetched_at":1}"#),
            (":1,", ":1, "),
            (r#""a""#, r#""\u0061""#),
        ] {
            let bad = json.replacen(from, to, 1);

            assert_ne!(bad, json);
            assert_eq!(
                LimitsReport::parse(bad.as_bytes()),
                Err(Invalid::NotCanonical),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_fitted_report_is_within_every_bound() {
        let fit = |accounts: Vec<AccountLimits>| {
            let report = LimitsReport::fit(Int53::MAX, accounts);

            assert_eq!(
                LimitsReport::new(report.fetched_at, report.accounts.clone()).as_ref(),
                Ok(&report)
            );
            report.accounts
        };

        assert_eq!(fit((0..25).map(|i| account(i, 0..1)).collect()).len(), 20);
        assert_eq!(fit(vec![account(0, 0..15)])[0].limits.len(), 10);
        assert_eq!(
            fit(vec![account(0, 0..2), account(0, 1..3)]),
            [account(0, 0..3)]
        );
        assert_eq!(Percent::fit(-3.0), Percent(0));
        assert_eq!(Percent::fit(76.5), Percent(77));
        assert_eq!(Percent::fit(1e300), Percent::MAX);
    }

    #[test]
    fn each_limit_of_a_report_holds_at_its_bound() {
        let report = |accounts| LimitsReport::new(Int53::MAX, accounts);
        let accounts = |n| report((0..n).map(|i| account(i, 0..1)).collect());

        assert!(accounts(20).is_ok());
        assert_eq!(accounts(21), Err(Invalid::TooManyReportAccounts));
        assert!(report(vec![account(0, 0..10)]).is_ok());
        assert_eq!(report(vec![account(0, 0..11)]), Err(Invalid::TooManyLimits));
        assert_eq!(
            report(vec![account(0, 0..6), account(0, 6..11)]),
            Err(Invalid::TooManyLimits)
        );
        assert_eq!(
            report(vec![account(0, 0..1), account(0, 0..1)]),
            Err(Invalid::LimitTwice)
        );
    }
}
