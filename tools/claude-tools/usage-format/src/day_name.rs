use std::fmt;
use std::str::FromStr;

use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use jiff::tz::Offset;
use serde::{Deserialize, Serialize};

use crate::int53::Int53;
use crate::invalid::Invalid;

/// The first day that has totals.
pub const FIRST_DAY: Date = Date::constant(2026, 12, 1);

/// The UTC date and time at `seconds` since the epoch.
pub fn utc_time(seconds: Int53) -> DateTime {
    let time = i64::try_from(u64::from(seconds))
        .ok()
        .and_then(|seconds| Timestamp::from_second(seconds).ok())
        .unwrap_or(Timestamp::MAX);

    Offset::UTC.to_datetime(time)
}

/// The UTC date at `seconds` since the epoch.
pub fn utc_date(seconds: Int53) -> Date {
    utc_time(seconds).date()
}

/// A UTC day from [`FIRST_DAY`] on, written like `2026-12-31`, which is safe as a file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DayName(Date);

impl DayName {
    /// The date of the day.
    pub fn date(self) -> Date {
        self.0
    }

    /// How many days `today` is after the day, negative for a later day.
    pub fn age(self, today: Date) -> i64 {
        today.duration_since(self.0).as_hours() / 24
    }

    /// Returns the day when it is at most one day after `today`.
    ///
    /// # Errors
    ///
    /// When the day is later.
    pub fn until_tomorrow(self, today: Date) -> Result<Self, Invalid> {
        let latest = today.tomorrow().unwrap_or(today);

        (self.0 <= latest)
            .then_some(self)
            .ok_or(Invalid::DayTooLate)
    }
}

impl TryFrom<Date> for DayName {
    type Error = Invalid;

    fn try_from(date: Date) -> Result<Self, Invalid> {
        (date >= FIRST_DAY)
            .then_some(Self(date))
            .ok_or(Invalid::DayTooEarly)
    }
}

impl FromStr for DayName {
    type Err = Invalid;

    fn from_str(text: &str) -> Result<Self, Invalid> {
        let date: Date = text.parse().map_err(|_| Invalid::DayName)?;

        // The parser takes other spellings of a date too.
        if date.to_string() != text {
            return Err(Invalid::DayName);
        }

        Self::try_from(date)
    }
}

impl TryFrom<String> for DayName {
    type Error = Invalid;

    fn try_from(text: String) -> Result<Self, Invalid> {
        text.parse()
    }
}

impl From<DayName> for String {
    fn from(day: DayName) -> Self {
        day.to_string()
    }
}

impl fmt::Display for DayName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn a_day_is_a_real_date_in_one_spelling() {
        let day: DayName = "2028-02-29".parse().unwrap();

        assert_eq!(day.date(), date(2028, 2, 29));
        assert_eq!(day.to_string(), "2028-02-29");

        for bad in [
            "",
            "..",
            "2027-02-29",
            "2027-13-01",
            "20270101",
            "2027-1-1",
            "2027-01-01T00:00",
            " 2027-01-01",
            "2027-01-01/",
            "+002027-01-01",
        ] {
            let parsed: Result<DayName, Invalid> = bad.parse();

            assert_eq!(parsed, Err(Invalid::DayName), "{bad:?}");
        }
    }

    #[test]
    fn a_day_is_between_the_first_and_tomorrow() {
        let first: Result<DayName, Invalid> = "2026-12-01".parse();
        let before: Result<DayName, Invalid> = "2026-11-30".parse();
        let new_year: DayName = "2027-01-01".parse().unwrap();

        assert!(first.is_ok());
        assert_eq!(new_year.age(date(2027, 3, 1)), 59);
        assert_eq!(new_year.age(date(2026, 12, 31)), -1);
        assert_eq!(before, Err(Invalid::DayTooEarly));
        assert_eq!(new_year.until_tomorrow(date(2026, 12, 31)), Ok(new_year));
        assert_eq!(
            new_year.until_tomorrow(date(2026, 12, 30)),
            Err(Invalid::DayTooLate)
        );
    }

    #[test]
    fn a_date_changes_at_midnight_utc() {
        let at = |seconds| utc_date(Int53::try_from(seconds).unwrap());

        assert_eq!(at(0), date(1970, 1, 1));
        assert_eq!(at(1_798_761_599), date(2026, 12, 31));
        assert_eq!(at(1_798_761_600), date(2027, 1, 1));
        assert_eq!(utc_date(Int53::MAX), date(9999, 12, 30));
    }
}
