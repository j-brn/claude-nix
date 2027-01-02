use std::fmt;

use serde::{Deserialize, Serialize};

use crate::invalid::Invalid;

/// The most characters of an account label.
pub const MAX_ACCOUNT_LEN: usize = 100;
/// The most characters of a model name.
pub const MAX_MODEL_LEN: usize = 80;
/// The most characters of a project name.
pub const MAX_PROJECT_LEN: usize = 60;
/// The most characters of a limit name.
pub const MAX_LIMIT_NAME_LEN: usize = 40;
/// The most characters of a machine name.
pub const MAX_MACHINE_LEN: usize = 32;
/// The most characters of a task name.
pub const MAX_TASK_NAME_LEN: usize = 32;

/// The model or project that stands for all those not named.
pub const OTHER: &str = "(other)";
/// The project of a session that belongs to none.
pub const UNKNOWN: &str = "(unknown)";
/// The project of a session that matches more than one.
pub const AMBIGUOUS: &str = "(ambiguous)";

macro_rules! text_type {
    ($(#[$doc:meta])* $name:ident, $valid:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            /// Takes `text` as it is.
            ///
            /// # Errors
            ///
            /// When `text` is not valid.
            pub fn new(text: impl Into<String>) -> Result<Self, Invalid> {
                Self::try_from(text.into())
            }

            /// The text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = Invalid;

            fn try_from(text: String) -> Result<Self, Invalid> {
                let valid: fn(&str) -> bool = $valid;

                valid(&text).then_some(Self(text)).ok_or(Invalid::$name)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

/// The valid text nearest to `text`: at most `max` characters, each that is not allowed replaced.
fn fitted(text: &str, max: usize, allowed: fn(u8) -> bool, replacement: char) -> String {
    if text.is_empty() {
        return replacement.to_string();
    }

    text.chars()
        .take(max)
        .map(|c| match u8::try_from(c) {
            Ok(b) if c.is_ascii() && allowed(b) => c,
            _ => replacement,
        })
        .collect()
}

fn account_byte(b: u8) -> bool {
    matches!(b, b' '..=b'~') && !matches!(b, b'"' | b'\\')
}

fn limit_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b" ._()-".contains(&b)
}

fn project_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_-".contains(&b)
}

fn made_of(text: &str, max: usize, allowed: fn(u8) -> bool) -> bool {
    (1..=max).contains(&text.len()) && text.bytes().all(allowed)
}

text_type! {
    /// The label of an account.
    Account,
    |text| made_of(text, MAX_ACCOUNT_LEN, account_byte)
}

text_type! {
    /// The name of a model, or [`OTHER`].
    Model,
    |text| text == OTHER || made_of(text, MAX_MODEL_LEN, |b| {
        b.is_ascii_alphanumeric() || b"._:/-".contains(&b)
    })
}

text_type! {
    /// The name of a project, or [`OTHER`], [`UNKNOWN`] or [`AMBIGUOUS`].
    Project,
    |text| [OTHER, UNKNOWN, AMBIGUOUS].contains(&text) || made_of(text, MAX_PROJECT_LEN, project_byte)
}

text_type! {
    /// The name of a limit of an account.
    LimitName,
    |text| made_of(text, MAX_LIMIT_NAME_LEN, limit_name_byte)
}

text_type! {
    /// The name of a machine, which is safe as a file name. `limits` is refused, because the
    /// service has a directory of that name beside those of the machines.
    Machine,
    |text| text != "limits" && made_of(text, MAX_MACHINE_LEN, |b| {
        matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-')
    })
}

text_type! {
    /// The name of a task: its id, or the name it was given. It is safe as a file name.
    TaskName,
    |text| !text.starts_with('-') && made_of(text, MAX_TASK_NAME_LEN, |b| {
        matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-')
    })
}

impl Account {
    /// The label nearest to `text`: cut to its length, with `?` for each character that a label
    /// cannot hold.
    pub fn fit(text: &str) -> Self {
        Self(fitted(text, MAX_ACCOUNT_LEN, account_byte, '?'))
    }

    /// The account that stands for all those not named.
    pub fn other() -> Self {
        Self(OTHER.to_owned())
    }
}

impl Model {
    /// The model called `name`, or [`OTHER`] when that is no valid name.
    pub fn fit(name: &str) -> Self {
        Self::new(name).unwrap_or_else(|_| Self::other())
    }

    /// The model that stands for all those not named.
    pub fn other() -> Self {
        Self(OTHER.to_owned())
    }
}

impl Project {
    /// The project whose name is the end of `name`, or [`OTHER`] when `name` has a character that
    /// a project cannot hold.
    pub fn fit(name: &str) -> Self {
        if name.is_empty() || !name.bytes().all(project_byte) {
            return Self::other();
        }

        Self(name[name.len().saturating_sub(MAX_PROJECT_LEN)..].to_owned())
    }

    /// The project that stands for all those not named.
    pub fn other() -> Self {
        Self(OTHER.to_owned())
    }

    /// The project of a session that belongs to none.
    pub fn unknown() -> Self {
        Self(UNKNOWN.to_owned())
    }

    /// The project of a session that matches more than one.
    pub fn ambiguous() -> Self {
        Self(AMBIGUOUS.to_owned())
    }
}

impl LimitName {
    /// The name nearest to `text`: cut to its length, with `_` for each character that a limit
    /// name cannot hold.
    pub fn fit(text: &str) -> Self {
        Self(fitted(text, MAX_LIMIT_NAME_LEN, limit_name_byte, '_'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fitted_name_is_valid() {
        let long = "x".repeat(200);
        let hostile = [
            "",
            "a\"b\\c",
            "\u{1b}[2J",
            "é\n",
            "../..",
            "(unknown)",
            &long,
        ];

        for text in hostile {
            let account = Account::fit(text);
            let model = Model::fit(text);
            let project = Project::fit(text);
            let limit = LimitName::fit(text);

            assert_eq!(Account::new(account.as_str()), Ok(account));
            assert_eq!(Model::new(model.as_str()), Ok(model));
            assert_eq!(Project::new(project.as_str()), Ok(project));
            assert_eq!(LimitName::new(limit.as_str()), Ok(limit));
        }

        assert_eq!(Account::fit("a\"é b").as_str(), "a?? b");
        assert_eq!(LimitName::fit("weekly/é").as_str(), "weekly__");
        assert_eq!(Model::fit("claude-x[1m]"), Model::other());
        assert_eq!(Project::fit("a.b"), Project::other());
        assert_eq!(Project::fit("(unknown)"), Project::other());
        assert_eq!(Project::fit(&format!("{long}-end")).as_str().len(), 60);
        assert!(
            Project::fit(&format!("{long}-end"))
                .as_str()
                .ends_with("-end")
        );
    }

    fn check<T>(new: fn(String) -> Result<T, Invalid>, max: usize, good: &[&str], bad: &[&str]) {
        assert!(new("a".repeat(max)).is_ok());
        assert!(new("a".repeat(max + 1)).is_err());
        assert!(new(String::new()).is_err());

        for text in good {
            assert!(new((*text).into()).is_ok(), "{text:?}");
        }

        for text in bad {
            assert!(new((*text).into()).is_err(), "{text:?}");
        }
    }

    #[test]
    fn each_name_has_its_characters_and_length() {
        check(
            Account::new,
            100,
            &["a b@c.example (Org)", "~"],
            &["a\"b", "a\\b", "a\nb", "\u{7f}", "é"],
        );
        check(
            Model::new,
            80,
            &["Qwen/Qwen3.5:9B_x-y", OTHER],
            &["a b", "(x)", UNKNOWN, "a\n"],
        );
        check(
            Project::new,
            60,
            &["-home-Me_x", OTHER, UNKNOWN, AMBIGUOUS],
            &["a.b", "a/b", "(x)", "é"],
        );
        check(
            LimitName::new,
            40,
            &["5-hour (all) v1.0_x"],
            &["a/b", "a\"b", "a\n"],
        );
        check(
            Machine::new,
            32,
            &["host-1", "-", "tasks"],
            &["limits", "Host", "a.b", "..", "a/b", "a_b"],
        );
        check(
            TaskName::new,
            32,
            &["task-1220-0815-2", "away-days", "0-"],
            &[
                "-a", "-", "Task", "a_b", "a.b", "..", "a/b", "a b", "a\n", "a\0", "é", OTHER,
            ],
        );
    }
}
