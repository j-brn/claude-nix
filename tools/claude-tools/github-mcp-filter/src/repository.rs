//! Names that become part of a request path: each is checked when it is made.

use std::fmt;

use serde::Deserialize;
use serde_json::{Map, Value};

const MAX_OWNER: usize = 39;
const MAX_NAME: usize = 100;

/// A repository, shown as `owner/name`.
#[derive(Debug)]
pub(crate) struct Repository(String);

impl Repository {
    /// Takes the arguments `owner` and `repo` of a tool, so that those left are its own.
    pub(crate) fn take(arguments: &mut Map<String, Value>) -> Result<Self, String> {
        let owner = arguments.remove("owner");
        let name = arguments.remove("repo");
        let owner = owner
            .as_ref()
            .and_then(Value::as_str)
            .filter(|owner| is_owner(owner))
            .ok_or("owner must be the name of a GitHub user or organization")?;
        let name = name
            .as_ref()
            .and_then(Value::as_str)
            .filter(|name| is_name(name))
            .ok_or("repo must be the name of a GitHub repository, without its owner")?;

        Ok(Self(format!("{owner}/{name}")))
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether `text` has the form of a user's or an organization's name.
pub(crate) fn is_owner(text: &str) -> bool {
    let plain = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric());
    // The name of an enterprise-managed user ends with an underscore and the enterprise's code.
    let (name, managed) = match text.split_once('_') {
        Some((name, code)) => (name, plain(code)),
        None => (text, true),
    };

    text.len() <= MAX_OWNER && managed && name.split('-').all(plain)
}

/// Whether `text` has the form of a repository's name.
pub(crate) fn is_name(text: &str) -> bool {
    text.len() <= MAX_NAME && is_segment(text)
}

/// Whether `text` stays one segment of a path, whatever a client or a server makes of the path.
pub(crate) fn is_segment(text: &str) -> bool {
    !matches!(text, "" | "." | "..")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The full SHA of a commit.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(try_from = "String")]
pub(crate) struct CommitSha(String);

impl TryFrom<String> for CommitSha {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let valid =
            text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));

        valid
            .then_some(Self(text))
            .ok_or("a commit must be named by its full SHA of 40 lower-case hex digits")
    }
}

impl fmt::Display for CommitSha {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn repository(owner: &str, repo: &str) -> Option<String> {
        let Value::Object(mut arguments) = json!({"owner": owner, "repo": repo}) else {
            unreachable!()
        };

        Repository::take(&mut arguments).ok().map(|r| r.to_string())
    }

    #[test]
    fn repositories_follow_githubs_patterns() {
        let longest = ("a".repeat(39), "r".repeat(100));

        assert_eq!(repository("o", "r").unwrap(), "o/r");
        assert_eq!(
            repository("My-Org9", ".git_hub-x.y").unwrap(),
            "My-Org9/.git_hub-x.y"
        );
        assert_eq!(
            repository("mona-cat_corp1", "r").unwrap(),
            "mona-cat_corp1/r"
        );
        assert!(repository(&longest.0, &longest.1).is_some());

        for owner in [
            "",
            "-a",
            "a-",
            "a--b",
            "_a",
            "a_",
            "a-_b",
            "a_b_c",
            "a_b-c",
            "a.b",
            "a/b",
            "..",
            "a b",
            "a\n",
            "é",
            "a%2f",
            &"a".repeat(40),
        ] {
            assert_eq!(repository(owner, "r"), None, "{owner:?}");
        }

        for name in [
            "",
            ".",
            "..",
            "a/b",
            "a b",
            "a\n",
            "é",
            "a?b",
            "a#b",
            "a%2e",
            "a\\b",
            &"r".repeat(101),
        ] {
            assert_eq!(repository("o", name), None, "{name:?}");
        }
    }

    #[test]
    fn a_commit_is_named_by_its_full_lower_case_sha() {
        let sha = "0123456789abcdef0123456789abcdef01234567";

        assert_eq!(
            CommitSha::try_from(sha.to_owned()).unwrap().to_string(),
            sha
        );

        for text in [
            "",
            "main",
            &sha[1..],
            &format!("{sha}0"),
            &sha.to_uppercase(),
        ] {
            assert!(CommitSha::try_from(text.to_owned()).is_err(), "{text:?}");
        }
    }
}
