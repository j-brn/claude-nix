//! Names that become part of a request path: each is checked when it is made.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;
use serde_json::{Map, Value};

const MAX_OWNER: usize = 39;
const MAX_NAME: usize = 100;
const MAX_FILE: usize = 255;
const MAX_REF: usize = 255;
/// What GitHub serves below the commit of a ref.
const COMMIT_ENDPOINTS: [&str; 7] = [
    "branches-where-head",
    "check-runs",
    "check-suites",
    "comments",
    "pulls",
    "status",
    "statuses",
];

/// With these in front, the lookup of a commit reads a name as the longer one of another ref.
const REF_PREFIXES: [&str; 4] = ["heads/", "tags/", "refs/", "pull/"];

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

impl FromStr for Repository {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.split_once('/')
            .is_some_and(|(owner, name)| is_owner(owner) && is_name(name))
            .then(|| Self(text.into()))
            .ok_or("a repository must be named as OWNER/REPO")
    }
}

// As GitHub compares them.
impl PartialEq for Repository {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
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

/// The file name of a workflow.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(try_from = "String")]
pub(crate) struct WorkflowFile(String);

impl TryFrom<String> for WorkflowFile {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let stem = text
            .strip_suffix(".yml")
            .or_else(|| text.strip_suffix(".yaml"));
        let valid = text.len() <= MAX_FILE
            && stem.is_some_and(|stem| !stem.starts_with('.') && is_segment(stem));

        valid.then_some(Self(text)).ok_or(
            "a workflow must be named by its file, such as ci.yml, without the directory and of \
             letters, digits and . _ - only",
        )
    }
}

impl fmt::Display for WorkflowFile {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The name of a branch or a tag that the proxy passes as part of a path.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(try_from = "String")]
pub(crate) struct GitRef(String);

impl TryFrom<String> for GitRef {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let valid = text.len() <= MAX_REF
            && text.split('/').all(|segment| {
                !matches!(segment, "" | "." | "..")
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._@+-".contains(&b))
            });

        if !valid {
            return Err(format!(
                "a branch or tag must have at most {MAX_REF} characters, only letters, digits and \
                 . _ @ + - /, and no part between slashes that is empty, . or .."
            ));
        }

        if text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("name a branch or a tag, not the SHA of a commit".into());
        }

        if text == "HEAD" || REF_PREFIXES.iter().any(|prefix| text.starts_with(prefix)) {
            return Err(
                "a branch or tag that is named HEAD or begins with heads/, tags/, refs/ or pull/ \
                 cannot be used, since GitHub looks up the commit of another ref by such a name"
                    .into(),
            );
        }

        if let Some((_, last)) = text.rsplit_once('/')
            && COMMIT_ENDPOINTS.contains(&last)
        {
            return Err(format!(
                "a branch or tag that ends with /{last} cannot be used, since GitHub reads that \
                 ending as another endpoint of a commit"
            ));
        }

        Ok(Self(text))
    }
}

impl fmt::Display for GitRef {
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

    #[test]
    fn a_repository_is_compared_as_github_does() {
        let named = |text: &str| -> Option<Repository> { text.parse().ok() };

        assert_eq!(named("Acme/App"), named("acme/aPP"));
        assert_ne!(named("acme/app"), named("acme/apq"));

        for text in [
            "",
            "acme",
            "acme/",
            "/app",
            "acme/app/x",
            "a b/app",
            "acme/..",
        ] {
            assert_eq!(named(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_workflow_is_named_by_its_file() {
        let is_file = |text: &str| WorkflowFile::try_from(text.to_owned()).is_ok();

        for text in ["ci.yml", "a.b_c-d.yaml", "_.yml", "-.yml", "a..yml"] {
            assert!(is_file(text), "{text:?}");
        }

        for text in [
            "",
            ".yml",
            "..yml",
            ".ci.yml",
            "ci",
            "ci.YML",
            "cixyml",
            "ci.yml.txt",
            "ci.yml\n",
            "a/ci.yml",
            "../ci.yml",
            ".github/workflows/ci.yml",
            "ci@1.yml",
            "c i.yml",
            "é.yml",
            "12345",
            &format!("{}.yml", "a".repeat(252)),
        ] {
            assert!(!is_file(text), "{text:?}");
        }
    }

    #[test]
    fn a_ref_is_a_branch_or_tag_that_the_proxy_passes() {
        let refusal = |text: &str| GitRef::try_from(text.to_owned()).err();

        for text in [
            "main",
            "feature/a_b-1.x",
            "deadbeef",
            "head",
            "feature/heads/main",
            "dependabot/npm/@types/node-1.2+3",
            "...",
            "status",
            "feature/status-page",
            "status/a",
            &"a".repeat(41),
            &"b".repeat(255),
        ] {
            assert_eq!(refusal(text), None, "{text:?}");
        }

        for text in [
            "",
            "/",
            ".",
            "..",
            "/main",
            "main/",
            "a//b",
            "a/./b",
            "a/../b",
            "a/..",
            "a b",
            "a\n",
            "a?b",
            "a#b",
            "a%2fb",
            "a\\b",
            "a:b",
            "a~1",
            "a^",
            "a*",
            "é",
            &"b".repeat(256),
        ] {
            assert!(
                refusal(text).unwrap().contains("must have at most"),
                "{text:?}"
            );
        }

        for sha in ["a".repeat(40), "A".repeat(40)] {
            assert!(refusal(&sha).unwrap().contains("not the SHA"), "{sha}");
        }

        for text in [
            "HEAD",
            "heads/main",
            "tags/v1",
            "refs/heads/main",
            "pull/5/head",
        ] {
            assert!(
                refusal(text).unwrap().contains("named HEAD or begins with"),
                "{text}"
            );
        }

        for ending in COMMIT_ENDPOINTS {
            let reason = refusal(&format!("feature/{ending}")).unwrap();

            assert!(
                reason.contains(&format!("ends with /{ending} ")),
                "{reason}"
            );
        }
    }
}
